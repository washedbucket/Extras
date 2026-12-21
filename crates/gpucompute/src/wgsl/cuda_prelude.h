typedef unsigned int uint;
template <class T> struct V2 {
  T x, y;
  V2() = default;
  __device__ explicit V2(T a) : x(a), y(a) {}
  __device__ V2(T a, T b) : x(a), y(b) {}
  template <class U> __device__ explicit V2(V2<U> const &o) : x(T(o.x)), y(T(o.y)) {}
  __device__ T &operator[](uint i) { return (&x)[i]; }
  __device__ T const &operator[](uint i) const { return (&x)[i]; }
};
template <class T> struct V3 {
  T x, y, z;
  V3() = default;
  __device__ explicit V3(T a) : x(a), y(a), z(a) {}
  __device__ V3(T a, T b, T c) : x(a), y(b), z(c) {}
  __device__ V3(V2<T> a, T c) : x(a.x), y(a.y), z(c) {}
  __device__ V3(T a, V2<T> b) : x(a), y(b.x), z(b.y) {}
  template <class U> __device__ explicit V3(V3<U> const &o) : x(T(o.x)), y(T(o.y)), z(T(o.z)) {}
  __device__ T &operator[](uint i) { return (&x)[i]; }
  __device__ T const &operator[](uint i) const { return (&x)[i]; }
};
template <class T> struct V4 {
  T x, y, z, w;
  V4() = default;
  __device__ explicit V4(T a) : x(a), y(a), z(a), w(a) {}
  __device__ V4(T a, T b, T c, T d) : x(a), y(b), z(c), w(d) {}
  __device__ V4(V2<T> a, T c, T d) : x(a.x), y(a.y), z(c), w(d) {}
  __device__ V4(T a, V2<T> b, T d) : x(a), y(b.x), z(b.y), w(d) {}
  __device__ V4(T a, T b, V2<T> c) : x(a), y(b), z(c.x), w(c.y) {}
  __device__ V4(V2<T> a, V2<T> b) : x(a.x), y(a.y), z(b.x), w(b.y) {}
  __device__ V4(V3<T> a, T d) : x(a.x), y(a.y), z(a.z), w(d) {}
  __device__ V4(T a, V3<T> b) : x(a), y(b.x), z(b.y), w(b.z) {}
  template <class U> __device__ explicit V4(V4<U> const &o) : x(T(o.x)), y(T(o.y)), z(T(o.z)), w(T(o.w)) {}
  __device__ T &operator[](uint i) { return (&x)[i]; }
  __device__ T const &operator[](uint i) const { return (&x)[i]; }
};

#define TYPES(T) typedef V2<T> w_##T##2; typedef V3<T> w_##T##3; typedef V4<T> w_##T##4;
TYPES(float) TYPES(int) TYPES(uint) TYPES(bool)

#define BIN(op)                                                                                            \
  template <class T> __device__ auto operator op(V2<T> a, V2<T> b) { return V2<decltype(a.x op b.x)>(a.x op b.x, a.y op b.y); } \
  template <class T> __device__ auto operator op(V3<T> a, V3<T> b) { return V3<decltype(a.x op b.x)>(a.x op b.x, a.y op b.y, a.z op b.z); } \
  template <class T> __device__ auto operator op(V4<T> a, V4<T> b) { return V4<decltype(a.x op b.x)>(a.x op b.x, a.y op b.y, a.z op b.z, a.w op b.w); } \
  template <class T> __device__ auto operator op(V2<T> a, T b) { return a op V2<T>(b); }                     \
  template <class T> __device__ auto operator op(V3<T> a, T b) { return a op V3<T>(b); }                     \
  template <class T> __device__ auto operator op(V4<T> a, T b) { return a op V4<T>(b); }                     \
  template <class T> __device__ auto operator op(T a, V2<T> b) { return V2<T>(a) op b; }                     \
  template <class T> __device__ auto operator op(T a, V3<T> b) { return V3<T>(a) op b; }                     \
  template <class T> __device__ auto operator op(T a, V4<T> b) { return V4<T>(a) op b; }
BIN(+) BIN(-) BIN(*) BIN(/) BIN(%) BIN(&) BIN(|) BIN(^)
BIN(==) BIN(!=) BIN(<) BIN(<=) BIN(>) BIN(>=)
#define SHIFT(op)                                                                                           \
  template <class T, class U> __device__ V2<T> operator op(V2<T> a, V2<U> b) { return V2<T>(a.x op b.x, a.y op b.y); } \
  template <class T, class U> __device__ V3<T> operator op(V3<T> a, V3<U> b) { return V3<T>(a.x op b.x, a.y op b.y, a.z op b.z); } \
  template <class T, class U> __device__ V4<T> operator op(V4<T> a, V4<U> b) { return V4<T>(a.x op b.x, a.y op b.y, a.z op b.z, a.w op b.w); }
SHIFT(<<) SHIFT(>>)

#define MAP1(name)                                                                                          \
  template <class T> __device__ V2<T> name(V2<T> a) { return V2<T>(name(a.x), name(a.y)); }                  \
  template <class T> __device__ V3<T> name(V3<T> a) { return V3<T>(name(a.x), name(a.y), name(a.z)); }       \
  template <class T> __device__ V4<T> name(V4<T> a) { return V4<T>(name(a.x), name(a.y), name(a.z), name(a.w)); }
#define MAP2(name)                                                                                          \
  template <class T> __device__ V2<T> name(V2<T> a, V2<T> b) { return V2<T>(name(a.x, b.x), name(a.y, b.y)); } \
  template <class T> __device__ V3<T> name(V3<T> a, V3<T> b) { return V3<T>(name(a.x, b.x), name(a.y, b.y), name(a.z, b.z)); } \
  template <class T> __device__ V4<T> name(V4<T> a, V4<T> b) { return V4<T>(name(a.x, b.x), name(a.y, b.y), name(a.z, b.z), name(a.w, b.w)); }
#define MAP3(name)                                                                                          \
  template <class T> __device__ V2<T> name(V2<T> a, V2<T> b, V2<T> c) { return V2<T>(name(a.x, b.x, c.x), name(a.y, b.y, c.y)); } \
  template <class T> __device__ V3<T> name(V3<T> a, V3<T> b, V3<T> c) { return V3<T>(name(a.x, b.x, c.x), name(a.y, b.y, c.y), name(a.z, b.z, c.z)); } \
  template <class T> __device__ V4<T> name(V4<T> a, V4<T> b, V4<T> c) { return V4<T>(name(a.x, b.x, c.x), name(a.y, b.y, c.y), name(a.z, b.z, c.z), name(a.w, b.w, c.w)); }

template <class T> __device__ V2<T> operator-(V2<T> a) { return V2<T>(T(0)) - a; }
template <class T> __device__ V3<T> operator-(V3<T> a) { return V3<T>(T(0)) - a; }
template <class T> __device__ V4<T> operator-(V4<T> a) { return V4<T>(T(0)) - a; }
__device__ inline int w_not(int a) { return ~a; }
__device__ inline uint w_not(uint a) { return ~a; }
__device__ inline bool w_lnot(bool a) { return !a; }
MAP1(w_not)
MAP1(w_lnot)
template <class T> __device__ V2<T> operator~(V2<T> a) { return w_not(a); }
template <class T> __device__ V3<T> operator~(V3<T> a) { return w_not(a); }
template <class T> __device__ V4<T> operator~(V4<T> a) { return w_not(a); }
template <class T> __device__ V2<T> operator!(V2<T> a) { return w_lnot(a); }
template <class T> __device__ V3<T> operator!(V3<T> a) { return w_lnot(a); }
template <class T> __device__ V4<T> operator!(V4<T> a) { return w_lnot(a); }

template <class To, class From> __device__ To as_type(From f) {
  static_assert(sizeof(To) == sizeof(From), "bitcast size");
  To t;
  memcpy(&t, &f, sizeof(To));
  return t;
}

__device__ inline float w_abs(float x) { return fabsf(x); }
__device__ inline int w_abs(int x) { return x < 0 ? int(0u - uint(x)) : x; }
__device__ inline uint w_abs(uint x) { return x; }
__device__ inline float w_min(float a, float b) { return fminf(a, b); }
__device__ inline float w_max(float a, float b) { return fmaxf(a, b); }
__device__ inline int w_min(int a, int b) { return a < b ? a : b; }
__device__ inline int w_max(int a, int b) { return a > b ? a : b; }
__device__ inline uint w_min(uint a, uint b) { return a < b ? a : b; }
__device__ inline uint w_max(uint a, uint b) { return a > b ? a : b; }
MAP1(w_abs)
MAP2(w_min)
MAP2(w_max)
template <class T> __device__ T w_clamp(T x, T lo, T hi) { return w_min(w_max(x, lo), hi); }

#define F1(name, expr)                          \
  __device__ inline float name(float x) { return expr; } \
  MAP1(name)
F1(w_acos, acosf(x))
F1(w_asin, asinf(x))
F1(w_atan, atanf(x))
F1(w_ceil, ceilf(x))
F1(w_cos, cosf(x))
F1(w_cosh, coshf(x))
F1(w_exp, expf(x))
F1(w_exp2, exp2f(x))
F1(w_floor, floorf(x))
F1(w_fract, x - floorf(x))
F1(w_rsqrt, 1.0f / sqrtf(x))
F1(w_log, logf(x))
F1(w_log2, log2f(x))
F1(w_rint, rintf(x))
F1(w_sin, sinf(x))
F1(w_sinh, sinhf(x))
F1(w_sqrt, sqrtf(x))
F1(w_tan, tanf(x))
F1(w_tanh, tanhf(x))
F1(w_trunc, truncf(x))
F1(w_saturate, fminf(fmaxf(x, 0.0f), 1.0f))
F1(w_sign, float((x > 0.0f) - (x < 0.0f)))
__device__ inline float w_atan2(float a, float b) { return atan2f(a, b); }
__device__ inline float w_pow(float a, float b) { return powf(a, b); }
__device__ inline float w_step(float e, float x) { return x >= e ? 1.0f : 0.0f; }
__device__ inline float w_fma(float a, float b, float c) { return fmaf(a, b, c); }
__device__ inline float w_fmod(float a, float b) { return fmodf(a, b); }
__device__ inline float w_smoothstep(float a, float b, float x) {
  float t = w_saturate((x - a) / (b - a));
  return t * t * (3.0f - 2.0f * t);
}
MAP2(w_atan2)
MAP2(w_pow)
MAP2(w_step)
MAP2(w_fmod)
MAP3(w_fma)
MAP3(w_smoothstep)

__device__ inline float w_dot(float a, float b) { return a * b; }
template <class T> __device__ T w_dot(V2<T> a, V2<T> b) { return a.x * b.x + a.y * b.y; }
template <class T> __device__ T w_dot(V3<T> a, V3<T> b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
template <class T> __device__ T w_dot(V4<T> a, V4<T> b) { return a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w; }
template <class V> __device__ float w_length(V a) { return sqrtf(w_dot(a, a)); }
__device__ inline float w_length(float a) { return w_abs(a); }
template <class V> __device__ float w_distance(V a, V b) { return w_length(a - b); }
template <class V> __device__ V w_normalize(V a) { return a / w_length(a); }
template <class T> __device__ V3<T> w_cross(V3<T> a, V3<T> b) {
  return V3<T>(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x);
}

__device__ inline uint w_popcount(uint x) { return __popc(x); }
__device__ inline int w_popcount(int x) { return int(__popc(uint(x))); }
__device__ inline uint w_reverse_bits(uint x) { return __brev(x); }
__device__ inline int w_reverse_bits(int x) { return int(__brev(uint(x))); }
MAP1(w_popcount)
MAP1(w_reverse_bits)

template <class T> __device__ T w_select(T f, T t, bool c) { return c ? t : f; }
template <class T> __device__ V2<T> w_select(V2<T> f, V2<T> t, V2<bool> c) { return V2<T>(c.x ? t.x : f.x, c.y ? t.y : f.y); }
template <class T> __device__ V3<T> w_select(V3<T> f, V3<T> t, V3<bool> c) { return V3<T>(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z); }
template <class T> __device__ V4<T> w_select(V4<T> f, V4<T> t, V4<bool> c) { return V4<T>(c.x ? t.x : f.x, c.y ? t.y : f.y, c.z ? t.z : f.z, c.w ? t.w : f.w); }
__device__ inline bool w_all(bool a) { return a; }
__device__ inline bool w_any(bool a) { return a; }
__device__ inline bool w_all(V2<bool> a) { return a.x && a.y; }
__device__ inline bool w_all(V3<bool> a) { return a.x && a.y && a.z; }
__device__ inline bool w_all(V4<bool> a) { return a.x && a.y && a.z && a.w; }
__device__ inline bool w_any(V2<bool> a) { return a.x || a.y; }
__device__ inline bool w_any(V3<bool> a) { return a.x || a.y || a.z; }
__device__ inline bool w_any(V4<bool> a) { return a.x || a.y || a.z || a.w; }

__device__ inline uint ldw(const uint *b, uint sz, uint a) { return (sz >= 4u && a <= sz - 4u) ? b[a >> 2] : 0u; }
__device__ inline void stw(uint *b, uint sz, uint a, uint v) { if (sz >= 4u && a <= sz - 4u) { b[a >> 2] = v; } }
__device__ inline int sd(int b, int a) { return (b == 0 || (b == -1 && a == (-2147483647 - 1))) ? 1 : b; }
__device__ inline uint sd(uint b, uint a) { return b == 0u ? 1u : b; }
__device__ inline int f2i(float x) { return x != x ? 0 : int(w_min(w_max(x, -2147483648.0f), 2147483520.0f)); }
__device__ inline uint f2u(float x) { return x != x ? 0u : uint(w_min(w_max(x, 0.0f), 4294967040.0f)); }
__device__ inline int sgn(int x) { return x > 0 ? 1 : (x < 0 ? -1 : 0); }
__device__ inline uint sgn(uint x) { return x > 0u ? 1u : 0u; }
MAP2(sd)
MAP1(sgn)
template <class T> __device__ auto f2i(V2<T> a) { return V2<int>(f2i(a.x), f2i(a.y)); }
template <class T> __device__ auto f2i(V3<T> a) { return V3<int>(f2i(a.x), f2i(a.y), f2i(a.z)); }
template <class T> __device__ auto f2i(V4<T> a) { return V4<int>(f2i(a.x), f2i(a.y), f2i(a.z), f2i(a.w)); }
template <class T> __device__ auto f2u(V2<T> a) { return V2<uint>(f2u(a.x), f2u(a.y)); }
template <class T> __device__ auto f2u(V3<T> a) { return V3<uint>(f2u(a.x), f2u(a.y), f2u(a.z)); }
template <class T> __device__ auto f2u(V4<T> a) { return V4<uint>(f2u(a.x), f2u(a.y), f2u(a.z), f2u(a.w)); }

__device__ inline uint clz_uint(uint x) { return uint(__clz(int(x))); }
__device__ inline int clz_int(int x) { return __clz(x); }
__device__ inline uint ctz_uint(uint x) { return x == 0u ? 32u : uint(__ffs(int(x)) - 1); }
__device__ inline int ctz_int(int x) { return int(ctz_uint(uint(x))); }
__device__ inline uint flb_uint(uint x) { return x == 0u ? 0xFFFFFFFFu : 31u - clz_uint(x); }
__device__ inline int flb_int(int x) { uint v = x < 0 ? ~uint(x) : uint(x); return v == 0u ? -1 : int(31u - clz_uint(v)); }
__device__ inline uint ftb_uint(uint x) { return x == 0u ? 0xFFFFFFFFu : ctz_uint(x); }
__device__ inline int ftb_int(int x) { return x == 0 ? -1 : int(ctz_uint(uint(x))); }
MAP1(clz_uint) MAP1(clz_int) MAP1(ctz_uint) MAP1(ctz_int) MAP1(flb_uint) MAP1(flb_int) MAP1(ftb_uint) MAP1(ftb_int)
__device__ inline uint extract_uint(uint e, uint o, uint c) { o = w_min(o, 32u); c = w_min(c, 32u - o); return c == 0u ? 0u : (e << (32u - o - c)) >> (32u - c); }
__device__ inline int extract_int(int e, uint o, uint c) { o = w_min(o, 32u); c = w_min(c, 32u - o); return c == 0u ? 0 : (e << (32u - o - c)) >> (32u - c); }
__device__ inline uint insert_uint(uint e, uint n, uint o, uint c) { o = w_min(o, 32u); c = w_min(c, 32u - o); if (c == 0u) { return e; } uint m = (c == 32u ? 0xFFFFFFFFu : ((1u << c) - 1u)) << o; return (e & ~m) | ((n << o) & m); }
__device__ inline int insert_int(int e, int n, uint o, uint c) { return int(insert_uint(uint(e), uint(n), o, c)); }
