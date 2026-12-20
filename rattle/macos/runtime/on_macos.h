// SPDX-License-Identifier: GPL-3.0-only

// What only macOS has of the runtime, for `rt.c`.

#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <mach/vm_page_size.h>
#include <os/lock.h>
#include <os/os_sync_wait_on_address.h>

#define page_bytes vm_page_size
// Below each stack, and clang looks at each page that a large frame skips.
#define GUARD vm_page_size

static void prepare(void) {}

// ---- Memory

static os_unfair_lock pages_lock = OS_UNFAIR_LOCK_INIT;
static void lock_pages(void) { os_unfair_lock_lock(&pages_lock); }
static void unlock_pages(void) { os_unfair_lock_unlock(&pages_lock); }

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

// ---- Threads

static u64 lowest_of_stack(void) {
  pthread_t self = pthread_self();
  return (u64)pthread_get_stackaddr_np(self) - pthread_get_stacksize_np(self);
}

// This runs before the thread's locals are freed, and a pthread key's destructor may not.
extern void _tlv_atexit(void (*run)(void *), void *argument);
static void at_thread_end(void (*run)(void *), void *argument) { _tlv_atexit(run, argument); }

struct first { void (*run)(void); sigset_t mask; };

static void *run_first(void *it) {
  struct first *first = it;
  pthread_sigmask(SIG_SETMASK, &first->mask, 0);
  first->run();
  return 0;
}

// Runs the program on a thread of its own, as the process's first stack can't grow enough.
static void on_large_stack(void (*run)(void)) {
  // This thread only waits. It takes no signals, so that the program's own threads decide about them.
  static struct first first;
  sigset_t all;
  sigfillset(&all);
  first.run = run;
  pthread_sigmask(SIG_SETMASK, &all, &first.mask);
  pthread_attr_t settings;
  pthread_t thread;
  pthread_attr_init(&settings);
  if (pthread_attr_setstacksize(&settings, USUAL_STACK) || pthread_create(&thread, &settings, run_first, &first))
    rt_overflow();
  // That returns only if C ended the thread. The process then lives as long as its other threads.
  pthread_join(thread, 0);
  pthread_exit(0);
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
