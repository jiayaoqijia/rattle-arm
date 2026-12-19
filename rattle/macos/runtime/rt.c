// SPDX-License-Identifier: GPL-3.0-only

// The runtime of a program that mirc compiled, on macOS: starting, aborting, memory, threads and SHA-256.
// `compiler/backend/runtime` is the one for x86-64 Linux, whose behaviour this follows.

#include "rt.h"
#include <errno.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <mach/vm_page_size.h>
#include <os/lock.h>
#include <os/os_sync_wait_on_address.h>
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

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

// ---- Memory. MIR's pages have 4096 bytes, and a page of this Mac has 16384. So a page that only parts of
// a mapping cover is unmapped when all of those are gone.

enum { SMALL = 4096, SLOTS = 1 << 14 };

static os_unfair_lock pages_lock = OS_UNFAIR_LOCK_INIT;
// Open addressing. Each has a page's address, plus the bits of its parts that are in use. A page that is in
// neither place is wholly in use.
static u64 partial[SLOTS];
static u32 partial_count;

static u64 *slot_of(u64 page) {
  u64 at = (page / vm_page_size * 0x9e3779b97f4a7c15ull) >> 50;
  while (partial[at] && (partial[at] & -(u64)vm_page_size) != page) at = (at + 1) % SLOTS;
  return &partial[at];
}

static void forget(u64 *slot) {
  *slot = 0;
  partial_count--;
  // The entries after it move back, if a search for them would stop at the gap.
  for (u64 at = (slot - partial + 1) % SLOTS; partial[at]; at = (at + 1) % SLOTS) {
    u64 it = partial[at];
    partial[at] = 0;
    *slot_of(it & -(u64)vm_page_size) = it;
  }
}

static u32 all_parts(void) { return (1u << vm_page_size / SMALL) - 1; }

// The library's heap wants its segments of 2 MiB aligned. It counts on Linux to place each mapping right below
// the last one, which macOS doesn't do, so this aligns what may be a segment.
static ptr map_fresh(u64 size) {
  enum { SEGMENT = 2 << 20 };
  if (size >= SEGMENT / 2) {
    mach_vm_address_t at = 0;
    kern_return_t failure = mach_vm_map(
        mach_task_self(), &at, size, SEGMENT - 1, VM_FLAGS_ANYWHERE, MEMORY_OBJECT_NULL, 0, FALSE,
        VM_PROT_READ | VM_PROT_WRITE, VM_PROT_READ | VM_PROT_WRITE, VM_INHERIT_COPY);
    return failure ? 0 : (ptr)at;
  }
  ptr at = mmap(0, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  return at == MAP_FAILED ? 0 : at;
}

ptr rt_map_pages(u64 size) {
  if (size > 1ull << 47) return 0;
  u64 page = vm_page_size, whole = (size + !size + page - 1) & -page;
  ptr at = map_fresh(whole);
  if (!at) return 0;
  u64 parts = (size % page + SMALL - 1) / SMALL;
  if (parts && parts < page / SMALL) {
    os_unfair_lock_lock(&pages_lock);
    if (partial_count < SLOTS / 4 * 3) {
      u64 last = (u64)at + whole - page;
      *slot_of(last) = last | ((1u << parts) - 1);
      partial_count++;
    }
    os_unfair_lock_unlock(&pages_lock);
  }
  return at;
}

// Parts of one page are gone. If the table is full, the page leaks.
static void unmap_parts(u64 page, u32 parts) {
  os_unfair_lock_lock(&pages_lock);
  u64 *slot = slot_of(page);
  u32 left = (*slot ? *slot & all_parts() : all_parts()) & ~parts;
  if (!left) {
    if (*slot) forget(slot);
    munmap((void *)page, vm_page_size);
  } else if (*slot) {
    *slot = page | left;
  } else if (partial_count < SLOTS / 4 * 3) {
    *slot = page | left;
    partial_count++;
  }
  os_unfair_lock_unlock(&pages_lock);
}

void rt_unmap_pages(ptr start, u64 size) {
  if (!size) return;
  u64 page = vm_page_size, low = (u64)start, high = low + ((size + SMALL - 1) & -(u64)SMALL);
  u64 first = (low + page - 1) & -page, last = high & -page;
  if (first > last) {
    u32 parts = ((1u << (high - low) / SMALL) - 1) << low % page / SMALL;
    unmap_parts(low & -page, parts);
    return;
  }
  if (low < first) unmap_parts(first - page, all_parts() & ~((1u << low % page / SMALL) - 1));
  if (last < high) unmap_parts(last, (1u << high % page / SMALL) - 1);
  if (first == last) return;
  os_unfair_lock_lock(&pages_lock);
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
  os_unfair_lock_unlock(&pages_lock);
}

ptr rt_remap_pages(ptr start, u64 size, u64 new_size) {
  if (!size || size > new_size) return 0;
  ptr at = rt_map_pages(new_size);
  if (!at) return 0;
  memcpy(at, start, size);
  rt_unmap_pages(start, size);
  return at;
}

// ---- Threads

// clang's frames aren't those of the backend that a program's stack sizes were chosen for, so each stack gets
// some times as much. Only what a thread touches takes memory.
enum { STACK_FACTOR = 4, ALTERNATE = 64 << 10 };
// Linux's usual limit, which `ulimit -s` gives there, is 8 MiB. This is also for a thread that names no size.
static const u64 USUAL_STACK = 256ull << 20;

struct thread { ptr entry, argument; };

// Where a fault is a stack overflow: the guard below this thread's stack. It is 0 until our code runs there.
static _Thread_local u64 stack_low;
static _Atomic u8 has_started;
_Thread_local u8 rt_is_first;

static void on_fault(int signal, siginfo_t *info, void *context) {
  u64 at = (u64)info->si_addr;
  if (stack_low && at < stack_low + vm_page_size && at + (64 << 20) >= stack_low) rt_abort(STACK_OVERFLOW);
  // The instruction then faults again, and kills the process.
  struct sigaction standard = {.sa_handler = SIG_DFL};
  sigaction(signal, &standard, 0);
}

static stack_t watch_stack(void) {
  pthread_t self = pthread_self();
  stack_low = (u64)pthread_get_stackaddr_np(self) - pthread_get_stacksize_np(self);
  ptr room = mmap(0, ALTERNATE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  stack_t alternate = {.ss_sp = room, .ss_size = ALTERNATE};
  if (room != MAP_FAILED) sigaltstack(&alternate, 0);
  return alternate;
}

static void *run_thread(void *it) {
  struct thread thread = *(struct thread *)it;
  munmap(it, vm_page_size);
  stack_t alternate = watch_stack();
  ((void (*)(ptr))thread.entry)(thread.argument);
  stack_t none = {.ss_flags = SS_DISABLE};
  sigaltstack(&none, 0);
  if (alternate.ss_sp != MAP_FAILED) munmap(alternate.ss_sp, ALTERNATE);
  return 0;
}

// Drops the locals of a thread that C started. This runs before they are freed, and a pthread key's
// destructor may not.
extern void _tlv_atexit(void (*run)(void *), void *argument);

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
  _tlv_atexit(end_thread, watch_stack().ss_sp);
}

_Noreturn void rt_exit(int status) {
  // C's handlers flush its output, and a program without C has none.
  if (rt_calls_c) exit(status);
  _exit(status);
}

static u8 start(void *(*run)(void *), void *argument, u64 stack_size, pthread_t *joined) {
  pthread_attr_t settings;
  pthread_t thread;
  pthread_attr_init(&settings);
  if (!joined) pthread_attr_setdetachstate(&settings, PTHREAD_CREATE_DETACHED);
  u64 size = (stack_size + vm_page_size - 1) & -(u64)vm_page_size;
  if (size < 64 << 10) size = 64 << 10;
  u8 is_started = !pthread_attr_setstacksize(&settings, size) && !pthread_create(joined ? joined : &thread, &settings, run, argument);
  pthread_attr_destroy(&settings);
  return is_started;
}

u8 rt_spawn(ptr entry, ptr argument, u64 stack_size) {
  if (stack_size > 1ull << 40) return 0;
  struct thread *it = mmap(0, vm_page_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
  if (it == MAP_FAILED) return 0;
  *it = (struct thread){entry, argument};
  if (start(run_thread, it, stack_size ? stack_size * STACK_FACTOR : USUAL_STACK, 0)) return 1;
  munmap(it, vm_page_size);
  return 0;
}

// A wait may end early, so no result matters.
void rt_wait(ptr word, u32 expected) { os_sync_wait_on_address(word, expected, 4, OS_SYNC_WAIT_ON_ADDRESS_NONE); }

void rt_wait_for(ptr word, u32 expected, u64 nanoseconds) {
  if (!nanoseconds) { sched_yield(); return; }
  os_sync_wait_on_address_with_timeout(
      word, expected, 4, OS_SYNC_WAIT_ON_ADDRESS_NONE, OS_CLOCK_MACH_ABSOLUTE_TIME, nanoseconds);
}

void rt_wake(ptr word, u32 count) {
  if (count >= 0x7fffffff) { os_sync_wake_by_address_all(word, 4, OS_SYNC_WAKE_BY_ADDRESS_NONE); return; }
  while (count-- && !os_sync_wake_by_address_any(word, 4, OS_SYNC_WAKE_BY_ADDRESS_NONE)) {}
}

// ---- Starting

static void *run_main(void *mask) {
  watch_stack();
  pthread_sigmask(SIG_SETMASK, mask, 0);
  has_started = rt_is_first = 1;
  rt_exit(rt_program());
}

// MIR finds the strings through a static: pointers to the first argument, to the first variable and past the
// last string, and then the same three for a list of their addresses.
static void record_inputs(char **arguments, char **variables) {
  u64 bytes = 0, count = 0;
  char **lists[2] = {arguments, variables};
  for (int k = 0; k < 2; k++)
    for (char **it = lists[k]; *it; it++, count++) bytes += strlen(*it) + 1;
  // Each list ends in a null.
  u64 list_bytes = (count + 2) * 8;
  ptr room = rt_map_pages(list_bytes + bytes);
  if (!room) rt_overflow();
  ptr *bounds = (ptr *)rt_inputs, *entry = (ptr *)room;
  ptr text = room + list_bytes;
  for (int k = 0; k < 2; k++) {
    bounds[k] = text;
    bounds[3 + k] = (ptr)entry;
    for (char **it = lists[k]; *it; it++) {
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

int main(int count, char **arguments, char **variables) {
  if (rt_inputs) record_inputs(arguments, variables);
  // Writing to a closed pipe gives an error, where it would have killed the process.
  signal(SIGPIPE, SIG_IGN);
  struct sigaction action = {.sa_sigaction = on_fault, .sa_flags = SA_SIGINFO | SA_ONSTACK};
  sigaction(SIGSEGV, &action, 0);
  sigaction(SIGBUS, &action, 0);
  // This thread only waits. It takes no signals, so that the program's own threads decide about them.
  sigset_t all, mask;
  sigfillset(&all);
  pthread_sigmask(SIG_SETMASK, &all, &mask);
  pthread_t thread;
  if (!start(run_main, &mask, USUAL_STACK, &thread)) rt_overflow();
  // That returns only if C ended the thread. The process then lives as long as its other threads.
  pthread_join(thread, 0);
  pthread_exit(0);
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
