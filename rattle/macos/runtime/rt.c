// SPDX-License-Identifier: GPL-3.0-only

// The runtime of a program that mirc compiled: starting, aborting, memory, threads and SHA-256. What macOS and
// Linux do differently is in `on_macos.h` and `on_linux.h`. `compiler/backend/runtime` is the one for x86-64
// Linux, whose behaviour this follows.

#define _GNU_SOURCE
#include "rt.h"
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

// clang's frames aren't those of the backend that a program's stack sizes were chosen for, so each stack gets
// some times as much. Only what a thread touches takes memory.
enum { STACK_FACTOR = 4, ALTERNATE = 64 << 10 };
// Linux's usual limit, which `ulimit -s` gives there, is 8 MiB. This is also for a thread that names no size.
static const u64 USUAL_STACK = 256ull << 20;

#ifdef __APPLE__
#include "on_macos.h"
#else
#include "on_linux.h"
#endif

u8 rt_program(void);
extern const ptr rt_inputs;
extern void (*const rt_thread_end)(void);
extern const u8 rt_calls_c;

// ---- Aborting

_Noreturn void rt_overflow(void) { rt_abort(STACK_OVERFLOW); }
void rt_type_overflow(void) { rt_abort(TYPE_OVERFLOW); }
void rt_no_method(void) { rt_unreachable(); }

// A system call that linux.c lacks.
u64 rt_no_call(const char *name) { return -(u64)38; }

// ---- Memory. MIR's pages have 4096 bytes, and a page of a Mac has 16384, as it may on Linux. So a page that only
// parts of a mapping cover is unmapped when all of those are gone.

enum { SMALL = 4096, SLOTS = 1 << 14 };

// Open addressing. Each has a page's address, plus the bits of its parts that are in use. A page that is in
// neither place is wholly in use.
static u64 partial[SLOTS];
static u32 partial_count;

static u64 *slot_of(u64 page) {
  u64 at = (page / page_bytes * 0x9e3779b97f4a7c15ull) >> 50;
  while (partial[at] && (partial[at] & -(u64)page_bytes) != page) at = (at + 1) % SLOTS;
  return &partial[at];
}

static void forget(u64 *slot) {
  *slot = 0;
  partial_count--;
  // The entries after it move back, if a search for them would stop at the gap.
  for (u64 at = (slot - partial + 1) % SLOTS; partial[at]; at = (at + 1) % SLOTS) {
    u64 it = partial[at];
    partial[at] = 0;
    *slot_of(it & -(u64)page_bytes) = it;
  }
}

static u32 all_parts(void) { return (1u << page_bytes / SMALL) - 1; }

ptr rt_map_pages(u64 size) {
  if (size > 1ull << 47) return 0;
  u64 page = page_bytes, whole = (size + !size + page - 1) & -page;
  ptr at = map_fresh(whole);
  if (!at) return 0;
  u64 parts = (size % page + SMALL - 1) / SMALL;
  if (parts && parts < page / SMALL) {
    lock_pages();
    if (partial_count < SLOTS / 4 * 3) {
      u64 last = (u64)at + whole - page;
      *slot_of(last) = last | ((1u << parts) - 1);
      partial_count++;
    }
    unlock_pages();
  }
  return at;
}

// Parts of one page are gone. If the table is full, the page leaks.
static void unmap_parts(u64 page, u32 parts) {
  lock_pages();
  u64 *slot = slot_of(page);
  u32 left = (*slot ? *slot & all_parts() : all_parts()) & ~parts;
  if (!left) {
    if (*slot) forget(slot);
    munmap((void *)page, page_bytes);
  } else if (*slot) {
    *slot = page | left;
  } else if (partial_count < SLOTS / 4 * 3) {
    *slot = page | left;
    partial_count++;
  }
  unlock_pages();
}

void rt_unmap_pages(ptr start, u64 size) {
  if (!size) return;
  if (page_bytes == SMALL) { munmap(start, size); return; }
  u64 page = page_bytes, low = (u64)start, high = low + ((size + SMALL - 1) & -(u64)SMALL);
  u64 first = (low + page - 1) & -page, last = high & -page;
  if (first > last) {
    u32 parts = ((1u << (high - low) / SMALL) - 1) << low % page / SMALL;
    unmap_parts(low & -page, parts);
    return;
  }
  if (low < first) unmap_parts(first - page, all_parts() & ~((1u << low % page / SMALL) - 1));
  if (last < high) unmap_parts(last, (1u << high % page / SMALL) - 1);
  if (first == last) return;
  lock_pages();
  if (partial_count) {
    if ((last - first) / page < SLOTS) {
      for (u64 at = first; at < last; at += page) {
        u64 *slot = slot_of(at);
        if (*slot) forget(slot);
      }
    } else {
      for (u32 k = 0; k < SLOTS; k++)
        while (partial[k] >= first && partial[k] < last) forget(&partial[k]);
    }
  }
  munmap((void *)first, last - first);
  unlock_pages();
}

ptr rt_remap_pages(ptr start, u64 size, u64 new_size) {
  if (!size || size > new_size) return 0;
#ifdef __linux__
  if (page_bytes == SMALL) return move_pages(start, size, new_size);
#endif
  ptr at = rt_map_pages(new_size);
  if (!at) return 0;
  memcpy(at, start, size);
  rt_unmap_pages(start, size);
  return at;
}

// ---- Threads

struct thread { ptr entry, argument; };

// Where a fault is a stack overflow: the guard below this thread's stack. It is 0 until our code runs there.
static _Thread_local u64 stack_low;
static _Atomic u8 has_started;
_Thread_local u8 rt_is_first;

static void on_fault(int signal, siginfo_t *info, void *context) {
  u64 at = (u64)info->si_addr;
  if (stack_low && at < stack_low + GUARD && at + (64 << 20) >= stack_low) rt_abort(STACK_OVERFLOW);
  // The instruction then faults again, and kills the process.
  struct sigaction standard = {.sa_handler = SIG_DFL};
  sigaction(signal, &standard, 0);
}

static stack_t watch_stack(void) {
  stack_low = lowest_of_stack();
  ptr room = mmap(0, ALTERNATE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  stack_t alternate = {.ss_sp = room, .ss_size = ALTERNATE};
  if (room != MAP_FAILED) sigaltstack(&alternate, 0);
  return alternate;
}

static void *run_thread(void *it) {
  struct thread thread = *(struct thread *)it;
  munmap(it, page_bytes);
  stack_t alternate = watch_stack();
  ((void (*)(ptr))thread.entry)(thread.argument);
  stack_t none = {.ss_flags = SS_DISABLE};
  sigaltstack(&none, 0);
  if (alternate.ss_sp != MAP_FAILED) munmap(alternate.ss_sp, ALTERNATE);
  return 0;
}

// Drops the locals of a thread that C started.
static void end_thread(void *alternate) {
  if (rt_thread_end) rt_thread_end();
  stack_t none = {.ss_flags = SS_DISABLE};
  sigaltstack(&none, 0);
  if (alternate != MAP_FAILED) munmap(alternate, ALTERNATE);
}

void rt_enter(void) {
  if (stack_low) return;
  // Our code starts with its `main`, so one of C's constructors can't call it.
  if (!has_started) rt_abort(USER_ABORT);
  at_thread_end(end_thread, watch_stack().ss_sp);
}

_Noreturn void rt_exit(int status) {
  // C's handlers flush its output, and a program without C has none.
  if (rt_calls_c) exit(status);
  _exit(status);
}

static u8 start(void *(*run)(void *), void *argument, u64 stack_size) {
  pthread_attr_t settings;
  pthread_t thread;
  pthread_attr_init(&settings);
  pthread_attr_setdetachstate(&settings, PTHREAD_CREATE_DETACHED);
  u64 size = (stack_size + page_bytes - 1) & -(u64)page_bytes;
  // glibc refuses less than 128 KiB on ARM.
  if (size < 256 << 10) size = 256 << 10;
  pthread_attr_setguardsize(&settings, GUARD);
  u8 is_started = !pthread_attr_setstacksize(&settings, size) && !pthread_create(&thread, &settings, run, argument);
  pthread_attr_destroy(&settings);
  return is_started;
}

u8 rt_spawn(ptr entry, ptr argument, u64 stack_size) {
  if (stack_size > 1ull << 40) return 0;
  struct thread *it = mmap(0, page_bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  if (it == MAP_FAILED) return 0;
  *it = (struct thread){entry, argument};
  if (start(run_thread, it, stack_size ? stack_size * STACK_FACTOR : USUAL_STACK)) return 1;
  munmap(it, page_bytes);
  return 0;
}

// ---- Starting

// MIR finds the strings through a static: pointers to the first argument, to the first variable and past the
// last string, and then the same three for a list of their addresses.
// glibc gives a null for a list of variables that C has cleared.
static void record_inputs(char **arguments, char **variables) {
  u64 bytes = 0, count = 0;
  char **lists[2] = {arguments, variables};
  for (int k = 0; k < 2; k++)
    for (char **it = lists[k]; it && *it; it++, count++) bytes += strlen(*it) + 1;
  // Each list ends in a null.
  u64 list_bytes = (count + 2) * 8;
  ptr room = rt_map_pages(list_bytes + bytes);
  if (!room) rt_overflow();
  ptr *bounds = (ptr *)rt_inputs, *entry = (ptr *)room;
  ptr text = room + list_bytes;
  for (int k = 0; k < 2; k++) {
    bounds[k] = text;
    bounds[3 + k] = (ptr)entry;
    for (char **it = lists[k]; it && *it; it++) {
      u64 size = strlen(*it) + 1;
      memcpy(text, *it, size);
      *entry++ = text;
      text += size;
    }
    *entry++ = 0;
  }
  bounds[2] = text;
  bounds[5] = (ptr)entry;
}

static void run_main(void) {
  watch_stack();
  has_started = rt_is_first = 1;
  rt_exit(rt_program());
}

int main(int count, char **arguments, char **variables) {
  prepare();
  if (rt_inputs) record_inputs(arguments, variables);
  // Writing to a closed pipe gives an error, where it would have killed the process.
  signal(SIGPIPE, SIG_IGN);
  struct sigaction action = {.sa_sigaction = on_fault, .sa_flags = SA_SIGINFO | SA_ONSTACK};
  sigaction(SIGSEGV, &action, 0);
  sigaction(SIGBUS, &action, 0);
  on_large_stack(run_main);
}

// ---- SHA-256. `Sha256.antt` defines both.

static u32 turned(u32 a, u32 k) { return u32_rotate_right(a, k); }

// `state` has a to h. The four words already include their constants.
void rt_sha256_rounds(ptr out, const u8 *state, const u8 *words) {
  u32 s[8], w[4];
  memcpy(s, state, 32);
  memcpy(w, words, 16);
  for (int k = 0; k < 4; k++) {
    u32 a = s[0], b = s[1], c = s[2], e = s[4], f = s[5], g = s[6];
    u32 one = s[7] + (turned(e, 6) ^ turned(e, 11) ^ turned(e, 25)) + (e & f ^ ~e & g) + w[k];
    u32 two = (turned(a, 2) ^ turned(a, 13) ^ turned(a, 22)) + (a & b ^ a & c ^ b & c);
    memmove(s + 1, s, 28);
    s[4] += one;
    s[0] = one + two;
  }
  memcpy(out, s, 32);
}

// The next four words of the schedule after 16.
void rt_sha256_schedule(ptr out, const u8 *words) {
  u32 w[20];
  memcpy(w, words, 64);
  for (int k = 16; k < 20; k++) {
    u32 a = w[k - 15], b = w[k - 2];
    w[k] = w[k - 16] + (turned(a, 7) ^ turned(a, 18) ^ a >> 3) + w[k - 7] + (turned(b, 17) ^ turned(b, 19) ^ b >> 10);
  }
  memcpy(out, w + 16, 16);
}
