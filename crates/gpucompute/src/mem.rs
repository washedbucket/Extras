//! Device memory sub-allocator. Vulkan caps the number of `vkAllocateMemory` calls (often 4096), so small buffers
//! share 64 MiB blocks handed out first-fit from a free list; big buffers get a block of their own. Blocks of
//! host-visible types stay mapped for their whole life.

use std::ffi::c_void;
use std::sync::Arc;

use crate::vk::{self, Nd};

const BLOCK: u64 = 64 << 20;
/// Requests of this size or more get their own memory object.
const DEDICATED: u64 = 16 << 20;

struct Block {
    memory: Nd,
    size: u64,
    ptr: *mut u8,
    /// Free ranges as (offset, length), sorted by offset and never adjacent.
    free: Vec<(u64, u64)>,
    dedicated: bool,
}

/// One allocation: where a buffer lives.
#[derive(Clone, Copy)]
pub struct Alloc {
    pub ty: u32,
    pub block: usize,
    pub offset: u64,
    pub size: u64,
    pub memory: Nd,
    /// Host pointer to the first byte, or null when the memory type is not host visible.
    pub ptr: *mut u8,
}

unsafe impl Send for Alloc {}
unsafe impl Sync for Alloc {}

pub struct Allocator {
    inst: Arc<vk::Instance>,
    dev: vk::Handle,
    host_visible: Vec<bool>,
    heaps: Vec<Vec<Option<Block>>>,
}

unsafe impl Send for Allocator {}

fn align_up(v: u64, a: u64) -> u64 {
    let a = a.max(1);
    v.div_ceil(a) * a
}

impl Allocator {
    pub fn new(inst: Arc<vk::Instance>, dev: vk::Handle, types: &[vk::MemoryType]) -> Allocator {
        Allocator {
            inst,
            dev,
            host_visible: types.iter().map(|t| t.property_flags & vk::MEM_HOST_VISIBLE != 0).collect(),
            heaps: types.iter().map(|_| Vec::new()).collect(),
        }
    }

    fn new_block(&mut self, ty: u32, size: u64, dedicated: bool) -> Result<Block, i32> {
        let info = vk::MemoryAllocateInfo {
            s_type: vk::ST_MEMORY_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            allocation_size: size,
            memory_type_index: ty,
        };
        let mut memory = 0;
        let r = unsafe { (self.inst.fns.allocate_memory)(self.dev, &info, std::ptr::null(), &mut memory) };
        if r != vk::SUCCESS {
            return Err(r);
        }
        let mut ptr = std::ptr::null_mut::<c_void>();
        if self.host_visible[ty as usize] {
            let r = unsafe { (self.inst.fns.map_memory)(self.dev, memory, 0, size, 0, &mut ptr) };
            if r != vk::SUCCESS {
                unsafe { (self.inst.fns.free_memory)(self.dev, memory, std::ptr::null()) };
                return Err(r);
            }
        }
        Ok(Block {
            memory,
            size,
            ptr: ptr as *mut u8,
            free: if dedicated { Vec::new() } else { vec![(0, size)] },
            dedicated,
        })
    }

    /// Finds room for `size` bytes aligned to `align` in memory type `ty`; the error is the Vulkan result code.
    pub fn alloc(&mut self, ty: u32, size: u64, align: u64) -> Result<Alloc, i32> {
        let size = size.max(1);
        let t = ty as usize;
        if size < DEDICATED {
            for (bi, slot) in self.heaps[t].iter_mut().enumerate() {
                let Some(block) = slot else { continue };
                if block.dedicated {
                    continue;
                }
                for i in 0..block.free.len() {
                    let (o, l) = block.free[i];
                    let a = align_up(o, align);
                    if a + size <= o + l {
                        let mut parts = Vec::new();
                        if a > o {
                            parts.push((o, a - o));
                        }
                        if a + size < o + l {
                            parts.push((a + size, o + l - a - size));
                        }
                        block.free.splice(i..=i, parts);
                        let ptr = if block.ptr.is_null() { block.ptr } else { unsafe { block.ptr.add(a as usize) } };
                        return Ok(Alloc { ty, block: bi, offset: a, size, memory: block.memory, ptr });
                    }
                }
            }
        }
        let dedicated = size >= DEDICATED;
        let want = if dedicated { size } else { BLOCK };
        let block = match self.new_block(ty, want, dedicated) {
            Ok(b) => b,
            // The big block did not fit; try exactly what was asked for.
            Err(_) if !dedicated => self.new_block(ty, align_up(size, align), false)?,
            Err(e) => return Err(e),
        };
        let mut block = block;
        if !dedicated {
            let len = block.size;
            block.free = if len > size { vec![(size, len - size)] } else { Vec::new() };
        }
        let (memory, ptr) = (block.memory, block.ptr);
        let bi = match self.heaps[t].iter().position(|b| b.is_none()) {
            Some(i) => {
                self.heaps[t][i] = Some(block);
                i
            }
            None => {
                self.heaps[t].push(Some(block));
                self.heaps[t].len() - 1
            }
        };
        Ok(Alloc { ty, block: bi, offset: 0, size, memory, ptr })
    }

    pub fn free(&mut self, a: Alloc) {
        let t = a.ty as usize;
        let Some(slot) = self.heaps[t].get_mut(a.block) else { return };
        let Some(block) = slot else { return };
        if block.dedicated {
            let memory = block.memory;
            let mapped = !block.ptr.is_null();
            *slot = None;
            self.release(memory, mapped);
            return;
        }
        let at = block.free.partition_point(|&(o, _)| o < a.offset);
        block.free.insert(at, (a.offset, a.size));
        // Merge with the neighbours.
        if at + 1 < block.free.len() && block.free[at].0 + block.free[at].1 == block.free[at + 1].0 {
            block.free[at].1 += block.free[at + 1].1;
            block.free.remove(at + 1);
        }
        if at > 0 && block.free[at - 1].0 + block.free[at - 1].1 == block.free[at].0 {
            block.free[at - 1].1 += block.free[at].1;
            block.free.remove(at);
        }
        let whole = block.free.len() == 1 && block.free[0].1 == block.size;
        let live = self.heaps[t].iter().flatten().count();
        if whole && live > 1 {
            let block = self.heaps[t][a.block].take().expect("block exists");
            self.release(block.memory, !block.ptr.is_null());
        }
    }

    fn release(&self, memory: Nd, mapped: bool) {
        unsafe {
            if mapped {
                (self.inst.fns.unmap_memory)(self.dev, memory);
            }
            (self.inst.fns.free_memory)(self.dev, memory, std::ptr::null());
        }
    }

    /// Frees every block; called once when the device goes away.
    pub fn release_all(&mut self) {
        let blocks: Vec<(Nd, bool)> =
            self.heaps.iter_mut().flat_map(|h| h.drain(..)).flatten().map(|b| (b.memory, !b.ptr.is_null())).collect();
        for (memory, mapped) in blocks {
            self.release(memory, mapped);
        }
    }
}
