uint as_u(float x) { return floatBitsToUint(x); }
uint as_u(int x) { return uint(x); }
uint as_u(uint x) { return x; }
int as_i(float x) { return floatBitsToInt(x); }
int as_i(uint x) { return int(x); }
int as_i(int x) { return x; }
float as_f(uint x) { return uintBitsToFloat(x); }
float as_f(int x) { return intBitsToFloat(x); }
float as_f(float x) { return x; }
float saturate(float x) { return clamp(x, 0.0, 1.0); }
float fmod(float a, float b) { return a - b * trunc(a / b); }
float sel(float f, float t, bool c) { return c ? t : f; }
int sel(int f, int t, bool c) { return c ? t : f; }
uint sel(uint f, uint t, bool c) { return c ? t : f; }
bool sel(bool f, bool t, bool c) { return c ? t : f; }
uvec2 as_u(vec2 x) { return floatBitsToUint(x); }
uvec2 as_u(ivec2 x) { return uvec2(x); }
uvec2 as_u(uvec2 x) { return x; }
ivec2 as_i(vec2 x) { return floatBitsToInt(x); }
ivec2 as_i(uvec2 x) { return ivec2(x); }
ivec2 as_i(ivec2 x) { return x; }
vec2 as_f(uvec2 x) { return uintBitsToFloat(x); }
vec2 as_f(ivec2 x) { return intBitsToFloat(x); }
vec2 as_f(vec2 x) { return x; }
vec2 saturate(vec2 x) { return clamp(x, 0.0, 1.0); }
vec2 fmod(vec2 a, vec2 b) { return a - b * trunc(a / b); }
vec2 sel(vec2 f, vec2 t, bool c) { return c ? t : f; }
ivec2 sel(ivec2 f, ivec2 t, bool c) { return c ? t : f; }
uvec2 sel(uvec2 f, uvec2 t, bool c) { return c ? t : f; }
bvec2 sel(bvec2 f, bvec2 t, bool c) { return c ? t : f; }
uvec3 as_u(vec3 x) { return floatBitsToUint(x); }
uvec3 as_u(ivec3 x) { return uvec3(x); }
uvec3 as_u(uvec3 x) { return x; }
ivec3 as_i(vec3 x) { return floatBitsToInt(x); }
ivec3 as_i(uvec3 x) { return ivec3(x); }
ivec3 as_i(ivec3 x) { return x; }
vec3 as_f(uvec3 x) { return uintBitsToFloat(x); }
vec3 as_f(ivec3 x) { return intBitsToFloat(x); }
vec3 as_f(vec3 x) { return x; }
vec3 saturate(vec3 x) { return clamp(x, 0.0, 1.0); }
vec3 fmod(vec3 a, vec3 b) { return a - b * trunc(a / b); }
vec3 sel(vec3 f, vec3 t, bool c) { return c ? t : f; }
ivec3 sel(ivec3 f, ivec3 t, bool c) { return c ? t : f; }
uvec3 sel(uvec3 f, uvec3 t, bool c) { return c ? t : f; }
bvec3 sel(bvec3 f, bvec3 t, bool c) { return c ? t : f; }
uvec4 as_u(vec4 x) { return floatBitsToUint(x); }
uvec4 as_u(ivec4 x) { return uvec4(x); }
uvec4 as_u(uvec4 x) { return x; }
ivec4 as_i(vec4 x) { return floatBitsToInt(x); }
ivec4 as_i(uvec4 x) { return ivec4(x); }
ivec4 as_i(ivec4 x) { return x; }
vec4 as_f(uvec4 x) { return uintBitsToFloat(x); }
vec4 as_f(ivec4 x) { return intBitsToFloat(x); }
vec4 as_f(vec4 x) { return x; }
vec4 saturate(vec4 x) { return clamp(x, 0.0, 1.0); }
vec4 fmod(vec4 a, vec4 b) { return a - b * trunc(a / b); }
vec4 sel(vec4 f, vec4 t, bool c) { return c ? t : f; }
ivec4 sel(ivec4 f, ivec4 t, bool c) { return c ? t : f; }
uvec4 sel(uvec4 f, uvec4 t, bool c) { return c ? t : f; }
bvec4 sel(bvec4 f, bvec4 t, bool c) { return c ? t : f; }
int sd(int b, int a) { return (b == 0 || (b == -1 && a == (-2147483647 - 1))) ? 1 : b; }
uint sd(uint b, uint a) { return b == 0u ? 1u : b; }
int f2i(float x) { return x != x ? 0 : int(clamp(x, -2147483648.0, 2147483520.0)); }
uint f2u(float x) { return x != x ? 0u : uint(clamp(x, 0.0, 4294967040.0)); }
int sgn(int x) { return sign(x); }
uint sgn(uint x) { return x > 0u ? 1u : 0u; }
uint popcount(uint x) { return uint(bitCount(x)); }
int popcount(int x) { return bitCount(x); }
uint clz_uint(uint x) { return uint(31 - findMSB(x)); }
int clz_int(int x) { return int(clz_uint(uint(x))); }
uint ctz_uint(uint x) { return x == 0u ? 32u : uint(findLSB(x)); }
int ctz_int(int x) { return int(ctz_uint(uint(x))); }
uint flb_uint(uint x) { return uint(findMSB(x)); }
int flb_int(int x) { return findMSB(x); }
uint ftb_uint(uint x) { return uint(findLSB(x)); }
int ftb_int(int x) { return findLSB(x); }
uint extract_uint(uint e, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); return c == 0u ? 0u : (e << (32u - o - c)) >> (32u - c); }
int extract_int(int e, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); return c == 0u ? 0 : (e << (32u - o - c)) >> (32u - c); }
uint insert_uint(uint e, uint n, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); if (c == 0u) { return e; } uint m = (c == 32u ? 0xFFFFFFFFu : ((1u << c) - 1u)) << o; return (e & ~m) | ((n << o) & m); }
int insert_int(int e, int n, uint o, uint c) { return int(insert_uint(uint(e), uint(n), o, c)); }
ivec2 sd(ivec2 b, ivec2 a) { return ivec2(sd(b.x, a.x), sd(b.y, a.y)); }
ivec2 sgn(ivec2 x) { return ivec2(sgn(x.x), sgn(x.y)); }
uvec2 sd(uvec2 b, uvec2 a) { return uvec2(sd(b.x, a.x), sd(b.y, a.y)); }
uvec2 sgn(uvec2 x) { return uvec2(sgn(x.x), sgn(x.y)); }
ivec2 f2i(vec2 x) { return ivec2(f2i(x.x), f2i(x.y)); }
uvec2 f2u(vec2 x) { return uvec2(f2u(x.x), f2u(x.y)); }
uvec2 popcount(uvec2 x) { return uvec2(popcount(x.x), popcount(x.y)); }
ivec2 popcount(ivec2 x) { return ivec2(popcount(x.x), popcount(x.y)); }
uvec2 clz_uint(uvec2 x) { return uvec2(clz_uint(x.x), clz_uint(x.y)); }
ivec2 clz_int(ivec2 x) { return ivec2(clz_int(x.x), clz_int(x.y)); }
uvec2 ctz_uint(uvec2 x) { return uvec2(ctz_uint(x.x), ctz_uint(x.y)); }
ivec2 ctz_int(ivec2 x) { return ivec2(ctz_int(x.x), ctz_int(x.y)); }
uvec2 flb_uint(uvec2 x) { return uvec2(flb_uint(x.x), flb_uint(x.y)); }
ivec2 flb_int(ivec2 x) { return ivec2(flb_int(x.x), flb_int(x.y)); }
uvec2 ftb_uint(uvec2 x) { return uvec2(ftb_uint(x.x), ftb_uint(x.y)); }
ivec2 ftb_int(ivec2 x) { return ivec2(ftb_int(x.x), ftb_int(x.y)); }
vec2 sel(vec2 f, vec2 t, bvec2 c) { return vec2(c.x ? t.x : f.x, c.y ? t.y : f.y); }
ivec2 sel(ivec2 f, ivec2 t, bvec2 c) { return ivec2(c.x ? t.x : f.x, c.y ? t.y : f.y); }
uvec2 sel(uvec2 f, uvec2 t, bvec2 c) { return uvec2(c.x ? t.x : f.x, c.y ? t.y : f.y); }
bvec2 and_b(bvec2 a, bvec2 c) { return bvec2(a.x && c.x, a.y && c.y); }
bvec2 or_b(bvec2 a, bvec2 c) { return bvec2(a.x || c.x, a.y || c.y); }
bvec2 xor_b(bvec2 a, bvec2 c) { return bvec2(a.x != c.x, a.y != c.y); }
ivec3 sd(ivec3 b, ivec3 a) { return ivec3(sd(b.x, a.x), sd(b.y, a.y), sd(b.z, a.z)); }
ivec3 sgn(ivec3 x) { return ivec3(sgn(x.x), sgn(x.y), sgn(x.z)); }
uvec3 sd(uvec3 b, uvec3 a) { return uvec3(sd(b.x, a.x), sd(b.y, a.y), sd(b.z, a.z)); }
uvec3 sgn(uvec3 x) { return uvec3(sgn(x.x), sgn(x.y), sgn(x.z)); }
ivec3 f2i(vec3 x) { return ivec3(f2i(x.x), f2i(x.y), f2i(x.z)); }
uvec3 f2u(vec3 x) { return uvec3(f2u(x.x), f2u(x.y), f2u(x.z)); }
uvec3 popcount(uvec3 x) { return uvec3(popcount(x.x), popcount(x.y), popcount(x.z)); }
ivec3 popcount(ivec3 x) { return ivec3(popcount(x.x), popcount(x.y), popcount(x.z)); }
uvec3 clz_uint(uvec3 x) { return uvec3(clz_uint(x.x), clz_uint(x.y), clz_uint(x.z)); }
ivec3 clz_int(ivec3 x) { return ivec3(clz_int(x.x), clz_int(x.y), clz_int(x.z)); }
uvec3 ctz_uint(uvec3 x) { return uvec3(ctz_uint(x.x), ctz_uint(x.y), ctz_uint(x.z)); }
ivec3 ctz_int(ivec3 x) { return ivec3(ctz_int(x.x), ctz_int(x.y), ctz_int(x.z)); }
uvec3 flb_uint(uvec3 x) { return uvec3(flb_uint(x.x), flb_uint(x.y), flb_uint(x.z)); }
ivec3 flb_int(ivec3 x) { return ivec3(flb_int(x.x), flb_int(x.y), flb_int(x.z)); }
uvec3 ftb_uint(uvec3 x) { return uvec3(ftb_uint(x.x), ftb_uint(x.y), ftb_uint(x.z)); }
ivec3 ftb_int(ivec3 x) { return ivec3(ftb_int(x.x), ftb_int(x.y), ftb_int(x.z)); }
vec3 sel(vec3 f, vec3 t, bvec3 c) { return vec3(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z); }
ivec3 sel(ivec3 f, ivec3 t, bvec3 c) { return ivec3(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z); }
uvec3 sel(uvec3 f, uvec3 t, bvec3 c) { return uvec3(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z); }
bvec3 and_b(bvec3 a, bvec3 c) { return bvec3(a.x && c.x, a.y && c.y, a.z && c.z); }
bvec3 or_b(bvec3 a, bvec3 c) { return bvec3(a.x || c.x, a.y || c.y, a.z || c.z); }
bvec3 xor_b(bvec3 a, bvec3 c) { return bvec3(a.x != c.x, a.y != c.y, a.z != c.z); }
ivec4 sd(ivec4 b, ivec4 a) { return ivec4(sd(b.x, a.x), sd(b.y, a.y), sd(b.z, a.z), sd(b.w, a.w)); }
ivec4 sgn(ivec4 x) { return ivec4(sgn(x.x), sgn(x.y), sgn(x.z), sgn(x.w)); }
uvec4 sd(uvec4 b, uvec4 a) { return uvec4(sd(b.x, a.x), sd(b.y, a.y), sd(b.z, a.z), sd(b.w, a.w)); }
uvec4 sgn(uvec4 x) { return uvec4(sgn(x.x), sgn(x.y), sgn(x.z), sgn(x.w)); }
ivec4 f2i(vec4 x) { return ivec4(f2i(x.x), f2i(x.y), f2i(x.z), f2i(x.w)); }
uvec4 f2u(vec4 x) { return uvec4(f2u(x.x), f2u(x.y), f2u(x.z), f2u(x.w)); }
uvec4 popcount(uvec4 x) { return uvec4(popcount(x.x), popcount(x.y), popcount(x.z), popcount(x.w)); }
ivec4 popcount(ivec4 x) { return ivec4(popcount(x.x), popcount(x.y), popcount(x.z), popcount(x.w)); }
uvec4 clz_uint(uvec4 x) { return uvec4(clz_uint(x.x), clz_uint(x.y), clz_uint(x.z), clz_uint(x.w)); }
ivec4 clz_int(ivec4 x) { return ivec4(clz_int(x.x), clz_int(x.y), clz_int(x.z), clz_int(x.w)); }
uvec4 ctz_uint(uvec4 x) { return uvec4(ctz_uint(x.x), ctz_uint(x.y), ctz_uint(x.z), ctz_uint(x.w)); }
ivec4 ctz_int(ivec4 x) { return ivec4(ctz_int(x.x), ctz_int(x.y), ctz_int(x.z), ctz_int(x.w)); }
uvec4 flb_uint(uvec4 x) { return uvec4(flb_uint(x.x), flb_uint(x.y), flb_uint(x.z), flb_uint(x.w)); }
ivec4 flb_int(ivec4 x) { return ivec4(flb_int(x.x), flb_int(x.y), flb_int(x.z), flb_int(x.w)); }
uvec4 ftb_uint(uvec4 x) { return uvec4(ftb_uint(x.x), ftb_uint(x.y), ftb_uint(x.z), ftb_uint(x.w)); }
ivec4 ftb_int(ivec4 x) { return ivec4(ftb_int(x.x), ftb_int(x.y), ftb_int(x.z), ftb_int(x.w)); }
vec4 sel(vec4 f, vec4 t, bvec4 c) { return vec4(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z, c.w ? t.w : f.w); }
ivec4 sel(ivec4 f, ivec4 t, bvec4 c) { return ivec4(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z, c.w ? t.w : f.w); }
uvec4 sel(uvec4 f, uvec4 t, bvec4 c) { return uvec4(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z, c.w ? t.w : f.w); }
bvec4 and_b(bvec4 a, bvec4 c) { return bvec4(a.x && c.x, a.y && c.y, a.z && c.z, a.w && c.w); }
bvec4 or_b(bvec4 a, bvec4 c) { return bvec4(a.x || c.x, a.y || c.y, a.z || c.z, a.w || c.w); }
bvec4 xor_b(bvec4 a, bvec4 c) { return bvec4(a.x != c.x, a.y != c.y, a.z != c.z, a.w != c.w); }
