// SPDX-License-Identifier: GPL-3.0-only

// Checks rt.h against plain definitions: all pairs of bytes, and edge cases of the wider types.

#include "rt.h"
#include <math.h>
#include <stdio.h>

static int failures;
#define CHECK(test) do { if (!(test)) { failures++; printf("%s:%d: %s\n", __FILE__, __LINE__, #test); } } while (0)

static i64 clamp(i64 a, i64 least, i64 most) { return a < least ? least : a > most ? most : a; }

static void bytes(void) {
  for (int a = 0; a < 256; a++) {
    CHECK(u8_leading_zeros(a) == (a ? __builtin_clz(a) - 24 : 8));
    CHECK(u8_count_ones(a) == __builtin_popcount(a));
    for (int b = 0; b < 256; b++) {
      int x = (i8)a, y = (i8)b;
      u8 flag, high;
      CHECK(u8_add_saturating(a, b) == clamp(a + b, 0, 255));
      CHECK(u8_sub_saturating(a, b) == clamp(a - b, 0, 255));
      CHECK(u8_mul_saturating(a, b) == clamp(a * b, 0, 255));
      CHECK(i8_add_saturating(x, y) == clamp(x + y, -128, 127));
      CHECK(i8_sub_saturating(x, y) == clamp(x - y, -128, 127));
      CHECK(i8_mul_saturating(x, y) == clamp(x * y, -128, 127));
      if (b) {
        CHECK((u8)u8_div_wrapping(a, b) == (u8)(a / b) && (u8)u8_rem_wrapping(a, b) == (u8)(a % b));
        CHECK((u8)i8_div_wrapping(x, y) == (u8)(x / y) && (u8)i8_rem_wrapping(x, y) == (u8)(x % y));
        CHECK(i8_div_saturating(x, y) == clamp(x / y, -128, 127));
      }
      for (int c = 0; c < 2; c++) {
        CHECK(u8_overflowing_add(a, b, c, &flag) == (u8)(a + b + c) && flag == (a + b + c > 255));
        CHECK(u8_overflowing_sub(a, b, c, &flag) == (u8)(a - b - c) && flag == (a - b - c < 0));
        CHECK(i8_overflowing_add(a, b, c, &flag) == (u8)(x + y + c) && flag == (x + y + c != (i8)(x + y + c)));
        CHECK(i8_overflowing_sub(a, b, c, &flag) == (u8)(x - y - c) && flag == (x - y - c != (i8)(x - y - c)));
      }
      CHECK(u8_overflowing_mul(a, b, &flag) == (u8)(a * b) && flag == (a * b > 255));
      CHECK(i8_overflowing_mul(a, b, &flag) == (u8)(x * y) && flag == (x * y != (i8)(x * y)));
      CHECK(u8_widening_mul(a, b, 255, 255, &high) == (u8)(a * b + 510) && high == (a * b + 510) >> 8);
      CHECK(i8_widening_mul(a, b, 0x80, 0xff, &high) == (u8)(x * y - 129) && high == (u8)((x * y - 129) >> 8));
      int product = 0, deposit = 0, extract = 0, at = 0;
      for (int k = 0; k < 8; k++) {
        if (b >> k & 1) {
          product ^= a << k;
          deposit |= (a >> at & 1) << k;
          extract |= (a >> k & 1) << at++;
        }
      }
      CHECK(u8_widening_carryless_mul(a, b, &high) == (u8)product && high == product >> 8);
      CHECK(u8_bit_deposit(a, b) == deposit && u8_bit_extract(a, b) == extract);
      u32 k = b % 8, pair = a << 8 | b;
      CHECK(u8_rotate_left(a, k) == (u8)(a << k | a >> (8 - k)));
      CHECK(u8_rotate_right(a, k) == (u8)(a >> k | a << (8 - k)));
      CHECK(u8_funnel_shl(a, b, k) == (u8)(pair << k >> 8) && u8_funnel_shr(a, b, k) == (u8)(pair >> k));
    }
    CHECK(i8_abs_wrapping(a) == (u8)((i8)a < 0 ? -(i8)a : (i8)a));
    CHECK(i8_abs_saturating(a) == clamp((i8)a < 0 ? -(i8)a : (i8)a, -128, 127));
  }
}

// The same product by 32-bit limbs.
static void wide(u128 a, u128 b, u128 c, u128 d) {
  u32 limbs[8] = {0};
  for (int i = 0; i < 4; i++) {
    u64 carry = 0;
    for (int j = 0; j < 4; j++) {
      u64 it = (u64)(u32)(a >> 32 * i) * (u32)(b >> 32 * j) + limbs[i + j] + carry;
      limbs[i + j] = (u32)it;
      carry = it >> 32;
    }
    limbs[i + 4] = (u32)carry;
  }
  for (int t = 0; t < 2; t++) {
    u64 carry = 0;
    for (int i = 0; i < 8; i++) {
      u64 it = (u64)limbs[i] + (i < 4 ? (u32)((t ? d : c) >> 32 * i) : 0) + carry;
      limbs[i] = (u32)it;
      carry = it >> 32;
    }
  }
  u128 low = 0, top = 0, high;
  for (int i = 3; i >= 0; i--) { low = low << 32 | limbs[i]; top = top << 32 | limbs[i + 4]; }
  CHECK(u128_widening_mul(a, b, c, d, &high) == low && high == top);
}

int main(void) {
  bytes();
  u128 edges[] = {0, 1, 2, (u64)-1, (u128)1 << 64, (u128)1 << 127, ((u128)1 << 127) - 1, -(u128)2, -(u128)1};
  int count = sizeof edges / sizeof *edges;
  for (int a = 0; a < count; a++)
    for (int b = 0; b < count; b++) {
      for (int c = 0; c < count; c++) wide(edges[a], edges[b], edges[c], edges[(a + c) % count]);
      // Two small signed numbers, whose product fits.
      u128 high;
      i128 x = (i64)(a - 4) * 1000003, y = (i64)(b - 4) * -777767, p = x * y - 5;
      CHECK(i128_widening_mul(x, y, -(u128)5, 0, &high) == (u128)p && high == (u128)(p >> 127));
    }
  CHECK(u128_leading_zeros(0) == 128 && u128_leading_zeros(1) == 127 && u128_leading_zeros((u128)1 << 64) == 63);
  CHECK(u128_trailing_zeros(0) == 128 && u128_trailing_zeros((u128)1 << 90) == 90);
  CHECK(u128_swap_bytes(1) == (u128)1 << 120 && u128_reverse_bits(1) == (u128)1 << 127);
  CHECK(u64_leading_zeros(0) == 64 && u16_trailing_zeros(0) == 16 && u32_count_ones(-1u) == 32);

  CHECK(f64_to_u8(255.9) == 255 && f64_to_u8(256) == 255 && f64_to_u8(-0.9) == 0 && f64_to_u8(NAN) == 0);
  CHECK(f64_to_i8(-128.9) == -128 && f64_to_i8(-1e300) == -128 && f64_to_i8(127.9) == 127 && f64_to_i8(-5.5) == -5);
  CHECK(f32_to_i64(0x1p63f) == ~AT_LEAST(i64) && f32_to_i64(-INFINITY) == AT_LEAST(i64));
  CHECK(f32_to_u64(0x1.fffffep63f) == 0xffffff0000000000ull && f32_to_u64(INFINITY) == (u64)-1);
  CHECK(f32_to_u128(0x1.fffffep127f) == (u128)0xffffff0000000000ull << 64 && f64_to_u128(0x1p200) == (u128)-1);
  CHECK(f64_to_i128(-0x1p127) == AT_LEAST(i128) && f64_to_i128(0x1p126) == (i128)1 << 126);
  CHECK(f64_round_even(2.5) == 2 && f64_round_even(3.5) == 4 && f64_round(2.5) == 3 && f64_round(-2.5) == -3);
  CHECK(f64_min(NAN, 1) == 1 && f64_min(1, NAN) == 1 && f64_max(NAN, 1) == 1 && f64_max(1, NAN) == 1);
  CHECK(signbit(f64_min(0.0, -0.0)) == 0 && signbit(f64_min(-0.0, 0.0)) != 0);
  CHECK(signbit(f64_minimum(0.0, -0.0)) && signbit(f64_minimum(-0.0, 0.0)) && !signbit(f64_maximum(-0.0, 0.0)));
  CHECK(f64_minimum(-3, 2) == -3 && f64_maximum(-3, 2) == 2 && f64_minimum(-3, -3) == -3 && f64_maximum(5, 5) == 5);
  CHECK(f64_is_nan(f64_minimum(NAN, 1)) && f64_is_nan(f64_maximum(1, NAN)));
  CHECK(f32_bits(f32_canonical(f32_from(0xffa00001u))) == 0x7fc00000u && f32_bits(f32_from(0x7fa00001u)) == 0x7fa00001u);
  CHECK(f64_rem(-7.5, 2) == -1.5 && f64_rem(7.5, -2) == 1.5 && f64_rem(1, INFINITY) == 1);
  CHECK(f64_bits(f64_abs(f64_from(0xfff0000000000001ull))) == 0x7ff0000000000001ull);
  if (!failures) puts("operators: ok");
  return failures != 0;
}
