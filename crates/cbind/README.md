# libc (own)

Cascade's own raw C library declarations, a stand-in for `libc` covering only what the workspace calls.
No dependencies. License: BSD 3-Clause.

## Mirrored API

- Types: `c_char` … `c_void` (from `core::ffi`), `size_t`, `ssize_t`, `pid_t`, `mode_t`, `rlim_t`,
  `__rlimit_resource_t`, `rlimit`.
- Unix: `setrlimit`, `getrlimit`, `setsid`, `getpid`, `open`, `close`, `RLIMIT_CPU/FSIZE/CORE/AS`, `EAGAIN`,
  `O_CLOEXEC`.
- Linux: `syscall`, `unshare`, `prctl`, `SYS_landlock_create_ruleset/add_rule/restrict_self`, `O_PATH`,
  `CLONE_NEWUSER`, `CLONE_NEWNET`, `PR_SET_NO_NEW_PRIVS`.
- Windows: `EAGAIN`.

## Known gaps

- Only Linux (x86_64, aarch64), macOS and Windows (`EAGAIN`) are covered. Struct layouts that are not known for a target
  (`stat` outside Linux x86_64/aarch64, pthread types outside Linux x86_64/aarch64 and macOS, FreeBSD's `sigset_t`) are
  left out so they fail to compile instead of being wrong. The aarch64 Linux layouts were written from the kernel ABI; they compile for `aarch64-unknown-linux-gnu` but were never run.
- No threads beyond `pthread_create/join/detach/self` and mutexes, no condition variables, no `dirent`, no `getaddrinfo`,
  no `epoll`/`kqueue`, no `termios`.
- Everything still links against the system C library; there are no raw syscalls.

## Added later

- Types `ptrdiff_t`, `intptr_t`, `uintptr_t`, `off_t`.
- Unix: errno values (`EPERM`, `ENOENT`, `EINTR`, `EIO`, `EBADF`, `ENOMEM`, `EACCES`, `EEXIST`, `EINVAL`, `ERANGE`,
  `ENOPROTOOPT`), `O_RDONLY/WRONLY/RDWR/CREAT`, `STD*_FILENO`, `malloc`, `calloc`, `realloc`, `free`, `memcpy`,
  `memmove`, `memset`, `memcmp`, `strlen`, `read`, `write`, `getuid`, `getppid`, `kill`.

## Added in the POSIX pass (`src/posix.rs`)

- errno: `__errno_location` / `__error` / `__errno`, `strerror`, more error values.
- Signals: `SIG*`, `SA_*`, `sigset_t`, `sigaction`, `signal`, `raise`, `sigaction()`, `sigemptyset`, `sigaddset`.
- Files: `O_*`, `S_IF*`, `F_*`, `lseek`, `fcntl`, `dup`, `dup2`, `pipe`, `unlink`, `rmdir`, `rename`, `mkdir`, `chdir`,
  `access`, `getcwd`, `ftruncate`, `fsync`, `stat`/`fstat`/`lstat` with `struct stat` (Linux x86_64 and aarch64).
- Sockets: `AF_*`, `SOCK_*`, `SOL_SOCKET`, `SO_*`, `IPPROTO_*`, `TCP_NODELAY`, `sockaddr`, `sockaddr_in`, `sockaddr_in6`,
  `sockaddr_storage`, `socket`, `bind`, `listen`, `accept`, `connect`, `send`, `recv`, `shutdown`, `setsockopt`,
  `getsockopt`, `getsockname`, `getpeername`, `poll`/`pollfd`.
- Time and memory: `timespec`, `timeval`, `clock_gettime`, `nanosleep`, `gettimeofday`, `time`, `mmap`, `munmap`,
  `mprotect`, `sysconf`.
- Processes and environment: `fork`, `waitpid`, `execvp`, `_exit`, `exit`, `abort`, `getenv`, `setenv`, `unsetenv`,
  `getgid`, `geteuid`, `getegid`.
- pthreads: `pthread_t`, `pthread_attr_t`, `pthread_mutex_t`, `pthread_create/join/detach/self/equal`, mutex calls,
  `sched_yield`.
