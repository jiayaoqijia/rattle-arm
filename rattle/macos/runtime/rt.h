// SPDX-License-Identifier: GPL-3.0-only

// What the C that mirc writes relies on: names for the types, MIR's operators that C lacks, and the
// runtime's routines. `logic/semantics` defines each operator, under the same or a similar name.

#pragma once

typedef unsigned char u8;
typedef unsigned short u16;
typedef unsigned int u32;
typedef unsigned long long u64;
typedef unsigned __int128 u128;
typedef signed char i8;
typedef short i16;
typedef int i32;
typedef long long i64;
typedef __int128 i128;
typedef float f32;
typedef double f64;
typedef u8 *ptr;
typedef struct {} unit;
// What C passes a struct of so many floats as.
#define FLOATS(bits, count) typedef struct { f##bits it[count]; } floats##bits##_##count;
FLOATS(32, 1) FLOATS(32, 2) FLOATS(32, 3) FLOATS(32, 4) FLOATS(64, 1) FLOATS(64, 2) FLOATS(64, 3) FLOATS(64, 4)

// The name that a linker knows a symbol of C by. macOS puts an underscore before it.
#define RT_TEXT(it) #it
#define RT_EXPANDED(it) RT_TEXT(it)
#define C_NAME(name) RT_EXPANDED(__USER_LABEL_PREFIX__) name

#define INLINE static inline __attribute__((always_inline, unused))
// For a short function of another file, which clang may inline here and otherwise calls there.
#define COPY extern inline __attribute__((gnu_inline))

// ---- Routines, in rt.c

enum { USER_ABORT, STACK_OVERFLOW, HEAP_OVERFLOW, TYPE_OVERFLOW, TABLE_OVERFLOW };

_Noreturn void rt_overflow(void);
void rt_type_overflow(void);
void rt_no_method(void);
u64 rt_no_call(const char *name);
ptr rt_map_pages(u64 size);
void rt_unmap_pages(ptr start, u64 size);
ptr rt_remap_pages(ptr start, u64 size, u64 new_size);
u8 rt_spawn(ptr entry, ptr argument, u64 stack_size);
void rt_wait(ptr word, u32 expected);
void rt_wait_for(ptr word, u32 expected, u64 nanoseconds);
void rt_wake(ptr word, u32 count);
void rt_sha256_rounds(ptr out, const u8 *state, const u8 *words);
void rt_sha256_schedule(ptr out, const u8 *words);

// Each function that C calls starts with the first, and the second ends a program.
void rt_enter(void);
_Noreturn void rt_exit(int status);

// Whether this thread runs `main`.
extern _Thread_local u8 rt_is_first;

// A panic ends the process with SIGILL, and an overflow with SIGTRAP, as upstream's runtime does.
INLINE _Noreturn void rt_abort(int kind) {
  if (kind == USER_ABORT) __asm__ volatile("udf #0");
  __builtin_trap();
}

// MIR that gets here faults, which the proofs rule out. So this only contains a bug.
INLINE _Noreturn void rt_unreachable(void) { __builtin_trap(); }

INLINE void rt_spin_loop(void) { __asm__ volatile("yield"); }

INLINE u8 rt_compare(ptr a, ptr b, u64 size) {
  int order = __builtin_memcmp(a, b, size);
  return (u8)((order > 0) - (order < 0));
}

INLINE u8 rt_fetch_bool_nand(ptr at, u8 by) {
  u8 old = __atomic_load_n(at, __ATOMIC_RELAXED);
  while (!__atomic_compare_exchange_n(at, &old, (u8)!(old & by), 1, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED)) {}
  return old;
}

// ---- Unaligned loads of tags

#define LOAD(T) INLINE T load_##T(const u8 *at) { T it; __builtin_memcpy(&it, at, sizeof it); return it; }
LOAD(u8) LOAD(u16) LOAD(u32) LOAD(u64)

// ---- Integers

#define INTEGERS(U, I, N)                                                                         \
  INLINE U U##_rotate_left(U a, u32 k) { return k ? (U)((U)(a << k) | (U)(a >> (N - k))) : a; }    \
  INLINE U U##_rotate_right(U a, u32 k) { return k ? (U)((U)(a >> k) | (U)(a << (N - k))) : a; }   \
  INLINE U U##_bit_deposit(U a, U mask) {                                                         \
    U out = 0;                                                                                    \
    for (; mask; mask &= (U)(mask - 1), a >>= 1)                                                  \
      if (a & 1) out |= mask & (U)(0 - mask);                                                     \
    return out;                                                                                   \
  }                                                                                               \
  INLINE U U##_bit_extract(U a, U mask) {                                                         \
    U out = 0;                                                                                    \
    for (U bit = 1; mask; mask &= (U)(mask - 1), bit <<= 1)                                       \
      if (a & mask & (U)(0 - mask)) out |= bit;                                                   \
    return out;                                                                                   \
  }                                                                                               \
  INLINE U I##_abs_wrapping(U a) { return (I)a < 0 ? (U)(0 - a) : a; }                            \
  INLINE U I##_abs_saturating(U a) {                                                              \
    U it = I##_abs_wrapping(a);                                                                   \
    return (I)it < 0 ? (U)(it - 1) : it;                                                          \
  }                                                                                               \
  /* The shift is less than the width. These give the high half and the low half. */              \
  INLINE U U##_funnel_shl(U high, U low, u32 k) {                                                 \
    return k ? (U)((U)(high << k) | (U)(low >> (N - k))) : high;                                  \
  }                                                                                               \
  INLINE U U##_funnel_shr(U high, U low, u32 k) {                                                 \
    return k ? (U)((U)(high << (N - k)) | (U)(low >> k)) : low;                                   \
  }
INTEGERS(u8, i8, 8)
INTEGERS(u16, i16, 16)
INTEGERS(u32, i32, 32)
INTEGERS(u64, i64, 64)
INTEGERS(u128, i128, 128)

#define BOTH_SIGNS(T, U, IS_MIN, MAX, MIN)                                                        \
  INLINE T T##_min(T a, T b) { return b < a ? b : a; }                                            \
  INLINE T T##_max(T a, T b) { return b > a ? b : a; }                                            \
  INLINE T T##_add_saturating(T a, T b) {                                                         \
    T out;                                                                                        \
    return __builtin_add_overflow(a, b, &out) ? (b < 0 ? MIN : MAX) : out;                        \
  }                                                                                               \
  INLINE T T##_sub_saturating(T a, T b) {                                                         \
    T out;                                                                                        \
    return __builtin_sub_overflow(a, b, &out) ? (b < 0 || (T)-1 > 0 ? ((T)-1 > 0 ? 0 : MAX) : MIN) : out; \
  }                                                                                               \
  INLINE T T##_mul_saturating(T a, T b) {                                                         \
    T out;                                                                                        \
    return __builtin_mul_overflow(a, b, &out) ? ((a < 0) != (b < 0) ? MIN : MAX) : out;           \
  }                                                                                               \
  INLINE T T##_div_wrapping(T a, T b) { return IS_MIN(a, b) ? a : (T)(a / b); }                   \
  INLINE T T##_div_saturating(T a, T b) { return IS_MIN(a, b) ? MAX : (T)(a / b); }               \
  INLINE T T##_rem_wrapping(T a, T b) { return IS_MIN(a, b) ? 0 : (T)(a % b); }                   \
  INLINE U T##_overflowing_add(U a, U b, u8 carry, u8 *overflows) {                               \
    T sum, all;                                                                                   \
    u8 first = __builtin_add_overflow((T)a, (T)b, &sum);                                          \
    u8 second = __builtin_add_overflow(sum, (T)carry, &all);                                      \
    *overflows = first ^ second;                                                                  \
    return (U)all;                                                                                \
  }                                                                                               \
  INLINE U T##_overflowing_sub(U a, U b, u8 carry, u8 *overflows) {                               \
    T sum, all;                                                                                   \
    u8 first = __builtin_sub_overflow((T)a, (T)b, &sum);                                          \
    u8 second = __builtin_sub_overflow(sum, (T)carry, &all);                                      \
    *overflows = first ^ second;                                                                  \
    return (U)all;                                                                                \
  }                                                                                               \
  INLINE U T##_overflowing_mul(U a, U b, u8 *overflows) {                                         \
    T all;                                                                                        \
    *overflows = __builtin_mul_overflow((T)a, (T)b, &all);                                        \
    return (U)all;                                                                                \
  }
#define NEVER(a, b) 0
#define AT_LEAST(T) ((T)((T)1 << (sizeof(T) * 8 - 1)))
#define IS_MIN_8(a, b) ((b) == -1 && (a) == AT_LEAST(i8))
#define IS_MIN_16(a, b) ((b) == -1 && (a) == AT_LEAST(i16))
#define IS_MIN_32(a, b) ((b) == -1 && (a) == AT_LEAST(i32))
#define IS_MIN_64(a, b) ((b) == -1 && (a) == AT_LEAST(i64))
#define IS_MIN_128(a, b) ((b) == -1 && (a) == AT_LEAST(i128))
BOTH_SIGNS(u8, u8, NEVER, (u8)-1, 0)
BOTH_SIGNS(u16, u16, NEVER, (u16)-1, 0)
BOTH_SIGNS(u32, u32, NEVER, (u32)-1, 0)
BOTH_SIGNS(u64, u64, NEVER, (u64)-1, 0)
BOTH_SIGNS(u128, u128, NEVER, (u128)-1, 0)
BOTH_SIGNS(i8, u8, IS_MIN_8, (i8)~AT_LEAST(i8), AT_LEAST(i8))
BOTH_SIGNS(i16, u16, IS_MIN_16, (i16)~AT_LEAST(i16), AT_LEAST(i16))
BOTH_SIGNS(i32, u32, IS_MIN_32, ~AT_LEAST(i32), AT_LEAST(i32))
BOTH_SIGNS(i64, u64, IS_MIN_64, ~AT_LEAST(i64), AT_LEAST(i64))
BOTH_SIGNS(i128, u128, IS_MIN_128, ~AT_LEAST(i128), AT_LEAST(i128))

// a * b + c + d: gives the low half, and stores the high half, which has the type's own sign.
#define WIDENING(T, U, WIDE, N)                                                                   \
  INLINE U T##_widening_mul(U a, U b, U c, U d, U *high) {                                        \
    WIDE all = (WIDE)(T)a * (WIDE)(T)b + (WIDE)(T)c + (WIDE)(T)d;                                 \
    *high = (U)(all >> N);                                                                        \
    return (U)all;                                                                                \
  }
WIDENING(u8, u8, u32, 8)
WIDENING(u16, u16, u64, 16)
WIDENING(u32, u32, u64, 32)
WIDENING(u64, u64, u128, 64)
WIDENING(i8, u8, i32, 8)
WIDENING(i16, u16, i64, 16)
WIDENING(i32, u32, i64, 32)
WIDENING(i64, u64, i128, 64)

INLINE u128 u128_widening_mul(u128 a, u128 b, u128 c, u128 d, u128 *high) {
  u64 a0 = (u64)a, a1 = (u64)(a >> 64), b0 = (u64)b, b1 = (u64)(b >> 64);
  u128 low = (u128)a0 * b0, left = (u128)a1 * b0, right = (u128)a0 * b1, top = (u128)a1 * b1;
  u128 middle = (low >> 64) + (u64)left + (u64)right;
  u128 sum = middle << 64 | (u64)low;
  top += (left >> 64) + (right >> 64) + (middle >> 64);
  u128 all = sum + c;
  top += all < sum;
  u128 both = all + d;
  top += both < all;
  *high = top;
  return both;
}

INLINE u128 i128_widening_mul(u128 a, u128 b, u128 c, u128 d, u128 *high) {
  u128 top, low = u128_widening_mul(a, b, c, d, &top);
  if ((i128)a < 0) top -= b;
  if ((i128)b < 0) top -= a;
  if ((i128)c < 0) top -= 1;
  if ((i128)d < 0) top -= 1;
  *high = top;
  return low;
}

#define CARRYLESS(U, N)                                                                           \
  INLINE U U##_widening_carryless_mul(U a, U b, U *high) {                                        \
    U low = 0, top = 0;                                                                           \
    for (u32 k = 0; k < N; k++)                                                                   \
      if (b >> k & 1) { low ^= (U)(a << k); if (k) top ^= (U)(a >> (N - k)); }                    \
    *high = top;                                                                                  \
    return low;                                                                                   \
  }                                                                                               \
  INLINE U U##_carryless_mul(U a, U b) { U high; return U##_widening_carryless_mul(a, b, &high); }
CARRYLESS(u8, 8)
CARRYLESS(u16, 16)
CARRYLESS(u32, 32)
CARRYLESS(u64, 64)
CARRYLESS(u128, 128)

INLINE u8 u8_leading_zeros(u8 a) { return a ? (u8)(__builtin_clz(a) - 24) : 8; }
INLINE u16 u16_leading_zeros(u16 a) { return a ? (u16)(__builtin_clz(a) - 16) : 16; }
INLINE u32 u32_leading_zeros(u32 a) { return a ? (u32)__builtin_clz(a) : 32; }
INLINE u64 u64_leading_zeros(u64 a) { return a ? (u64)__builtin_clzll(a) : 64; }
INLINE u128 u128_leading_zeros(u128 a) {
  return a >> 64 ? u64_leading_zeros((u64)(a >> 64)) : 64 + u64_leading_zeros((u64)a);
}
INLINE u8 u8_trailing_zeros(u8 a) { return a ? (u8)__builtin_ctz(a) : 8; }
INLINE u16 u16_trailing_zeros(u16 a) { return a ? (u16)__builtin_ctz(a) : 16; }
INLINE u32 u32_trailing_zeros(u32 a) { return a ? (u32)__builtin_ctz(a) : 32; }
INLINE u64 u64_trailing_zeros(u64 a) { return a ? (u64)__builtin_ctzll(a) : 64; }
INLINE u128 u128_trailing_zeros(u128 a) {
  return (u64)a ? u64_trailing_zeros((u64)a) : 64 + u64_trailing_zeros((u64)(a >> 64));
}
INLINE u8 u8_count_ones(u8 a) { return (u8)__builtin_popcount(a); }
INLINE u16 u16_count_ones(u16 a) { return (u16)__builtin_popcount(a); }
INLINE u32 u32_count_ones(u32 a) { return (u32)__builtin_popcount(a); }
INLINE u64 u64_count_ones(u64 a) { return (u64)__builtin_popcountll(a); }
INLINE u128 u128_count_ones(u128 a) { return u64_count_ones((u64)a) + u64_count_ones((u64)(a >> 64)); }
INLINE u8 u8_swap_bytes(u8 a) { return a; }
INLINE u16 u16_swap_bytes(u16 a) { return __builtin_bswap16(a); }
INLINE u32 u32_swap_bytes(u32 a) { return __builtin_bswap32(a); }
INLINE u64 u64_swap_bytes(u64 a) { return __builtin_bswap64(a); }
INLINE u128 u128_swap_bytes(u128 a) {
  return (u128)__builtin_bswap64((u64)a) << 64 | __builtin_bswap64((u64)(a >> 64));
}
INLINE u8 u8_reverse_bits(u8 a) { return __builtin_bitreverse8(a); }
INLINE u16 u16_reverse_bits(u16 a) { return __builtin_bitreverse16(a); }
INLINE u32 u32_reverse_bits(u32 a) { return __builtin_bitreverse32(a); }
INLINE u64 u64_reverse_bits(u64 a) { return __builtin_bitreverse64(a); }
INLINE u128 u128_reverse_bits(u128 a) {
  return (u128)__builtin_bitreverse64((u64)a) << 64 | __builtin_bitreverse64((u64)(a >> 64));
}

// ---- Floats. A result that is a NaN may be any NaN, except where a name says otherwise.

INLINE f32 f32_from(u32 bits) { f32 it; __builtin_memcpy(&it, &bits, 4); return it; }
INLINE f64 f64_from(u64 bits) { f64 it; __builtin_memcpy(&it, &bits, 8); return it; }
INLINE u32 f32_bits(f32 a) { u32 it; __builtin_memcpy(&it, &a, 4); return it; }
INLINE u64 f64_bits(f64 a) { u64 it; __builtin_memcpy(&it, &a, 8); return it; }

// From a float to an integer: towards zero, then to the nearest that fits, and 0 for a NaN. `limit`
// is the first power of two that is too large, which a float has exactly, unless it is infinite.
#define TO_INTEGER(F, T, MAX, MIN, LIMIT)                                                         \
  INLINE T F##_to_##T(F a) {                                                                      \
    if (a != a) return 0;                                                                         \
    if (a >= (F)LIMIT) return MAX;                                                                \
    if (a <= ((T)-1 > 0 ? (F)0 : -(F)LIMIT)) return MIN;                                          \
    return (T)a;                                                                                  \
  }
#define FLOATS(F, U, SUFFIX, QUIET)                                                               \
  INLINE u8 F##_is_nan(F a) { return (u8)(a != a); }                                              \
  INLINE F F##_canonical(F a) { return a != a ? F##_from(QUIET) : a; }                            \
  INLINE F F##_abs(F a) { return __builtin_fabs##SUFFIX(a); }                                     \
  INLINE F F##_copy_sign(F a, F b) { return __builtin_copysign##SUFFIX(a, b); }                   \
  INLINE F F##_sqrt(F a) { return __builtin_sqrt##SUFFIX(a); }                                    \
  INLINE F F##_trunc(F a) { return __builtin_trunc##SUFFIX(a); }                                  \
  INLINE F F##_floor(F a) { return __builtin_floor##SUFFIX(a); }                                  \
  INLINE F F##_ceil(F a) { return __builtin_ceil##SUFFIX(a); }                                    \
  INLINE F F##_round(F a) { return __builtin_round##SUFFIX(a); }                                  \
  INLINE F F##_round_even(F a) { return __builtin_roundeven##SUFFIX(a); }                         \
  INLINE F F##_rem(F a, F b) { return __builtin_fmod##SUFFIX(a, b); }                             \
  INLINE F F##_mul_add(F a, F b, F c) { return __builtin_fma##SUFFIX(a, b, c); }                  \
  INLINE F F##_min(F a, F b) { return a != a || b < a ? b : a; }                                  \
  INLINE F F##_max(F a, F b) { return a != a || a < b ? b : a; }                                  \
  INLINE F F##_minimum(F a, F b) {                                                                \
    if (a != a || b != b) return F##_from(QUIET);                                                 \
    if (a == b) return F##_from(F##_bits(a) | F##_bits(b) & (U)1 << (sizeof(U) * 8 - 1));         \
    return a < b ? a : b;                                                                         \
  }                                                                                               \
  INLINE F F##_maximum(F a, F b) {                                                                \
    if (a != a || b != b) return F##_from(QUIET);                                                 \
    if (a == b) return F##_from(F##_bits(a) & F##_bits(b));                                       \
    return a > b ? a : b;                                                                         \
  }                                                                                               \
  TO_INTEGER(F, u8, (u8)-1, 0, 0x1p8)                                                             \
  TO_INTEGER(F, u16, (u16)-1, 0, 0x1p16)                                                          \
  TO_INTEGER(F, u32, (u32)-1, 0, 0x1p32)                                                          \
  TO_INTEGER(F, u64, (u64)-1, 0, 0x1p64)                                                          \
  TO_INTEGER(F, i8, (i8)127, (i8)-128, 0x1p7)                                                     \
  TO_INTEGER(F, i16, (i16)32767, (i16)-32768, 0x1p15)                                             \
  TO_INTEGER(F, i32, ~AT_LEAST(i32), AT_LEAST(i32), 0x1p31)                                       \
  TO_INTEGER(F, i64, ~AT_LEAST(i64), AT_LEAST(i64), 0x1p63)                                       \
  TO_INTEGER(F, i128, ~AT_LEAST(i128), AT_LEAST(i128), 0x1p127)
FLOATS(f32, u32, f, 0x7fc00000u)
FLOATS(f64, u64, , 0x7ff8000000000000ull)
TO_INTEGER(f64, u128, (u128)-1, 0, 0x1p128)
INLINE u128 f32_to_u128(f32 a) { return f64_to_u128((f64)a); }
