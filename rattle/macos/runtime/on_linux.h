// SPDX-License-Identifier: GPL-3.0-only

// What only Linux for ARM has of the runtime, for `rt.c`.

#include <linux/futex.h>
#include <sys/syscall.h>
#include <time.h>

// 4096 bytes on most systems, and up to 65536 on some.
static u64 page_bytes;
// Below each stack. clang touches a large frame every 4 KiB, or every 64 KiB in some versions.
enum { GUARD = 1 << 20 };

static void prepare(void) { page_bytes = sysconf(_SC_PAGESIZE); }

// ---- Memory

static pthread_mutex_t pages_lock = PTHREAD_MUTEX_INITIALIZER;
static void lock_pages(void) { pthread_mutex_lock(&pages_lock); }
static void unlock_pages(void) { pthread_mutex_unlock(&pages_lock); }

static ptr map_fresh(u64 size) {
  enum { HUGE_PAGE = 2 << 20 };
  ptr at = mmap(0, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  if (at == MAP_FAILED) return 0;
  // As upstream's runtime does for a segment of the library's heap.
  if (size == HUGE_PAGE) madvise(at, size, MADV_HUGEPAGE);
  return at;
}

static ptr move_pages(ptr start, u64 size, u64 new_size) {
  if (new_size > 1ull << 47) return 0;
  ptr at = mremap(start, size, new_size, MREMAP_MAYMOVE);
  return at == MAP_FAILED ? 0 : at;
}

// ---- Threads

// Set until the process's first thread has asked for it, as `on_large_stack` makes that one's stack.
static u64 first_stack;

static u64 lowest_of_stack(void) {
  if (first_stack) {
    u64 low = first_stack;
    first_stack = 0;
    return low;
  }
  pthread_attr_t settings;
  void *low = 0;
  size_t size;
  if (pthread_getattr_np(pthread_self(), &settings)) rt_overflow();
  pthread_attr_getstack(&settings, &low, &size);
  pthread_attr_destroy(&settings);
  return (u64)low;
}

static pthread_key_t ending;
static void (*at_end)(void *);

// A thread runs the destructors of its keys in rounds. In the first, another key's may resume a call that a
// coroutine had suspended, and what `run` drops has to wait for that call.
static void in_second_round(void *argument) {
  static _Thread_local u8 is_second;
  if (is_second) { at_end(argument); return; }
  is_second = 1;
  pthread_setspecific(ending, argument);
}

static void make_key(void) {
  if (pthread_key_create(&ending, in_second_round)) rt_overflow();
}

static void at_thread_end(void (*run)(void *), void *argument) {
  static pthread_once_t once = PTHREAD_ONCE_INIT;
  __atomic_store_n(&at_end, run, __ATOMIC_RELEASE);
  pthread_once(&once, make_key);
  if (pthread_setspecific(ending, argument)) rt_overflow();
}

// Runs the program on this thread, which has the process's number, but on a larger stack. That doesn't return.
// A backtrace ends there, and so does what libc unwinds if C ends the thread.
static void on_large_stack(void (*run)(void)) {
  ptr room = mmap(0, GUARD + USUAL_STACK, PROT_READ | PROT_WRITE,
                  MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_STACK, -1, 0);
  if (room == MAP_FAILED || mprotect(room, GUARD, PROT_NONE)) rt_overflow();
  // The first byte would otherwise take 2 MiB.
  madvise(room, GUARD + USUAL_STACK, MADV_NOHUGEPAGE);
  first_stack = (u64)room;
  register void (*target)(void) __asm__("x16") = run;
  __asm__ volatile("mov x29, xzr\n\tmov x30, xzr\n\tmov sp, %0\n\tbr %1" : : "r"(room + GUARD + USUAL_STACK), "r"(target) : "memory");
  __builtin_unreachable();
}

static void futex(ptr word, int operation, u32 value, const struct timespec *time) {
  int before = errno;
  syscall(SYS_futex, word, operation, value, time, 0, 0);
  errno = before;
}

// A wait may end early, so no result matters.
void rt_wait(ptr word, u32 expected) { futex(word, FUTEX_WAIT_PRIVATE, expected, 0); }

void rt_wait_for(ptr word, u32 expected, u64 nanoseconds) {
  if (!nanoseconds) { sched_yield(); return; }
  struct timespec time = {nanoseconds / 1000000000, nanoseconds % 1000000000};
  futex(word, FUTEX_WAIT_PRIVATE, expected, &time);
}

void rt_wake(ptr word, u32 count) { futex(word, FUTEX_WAKE_PRIVATE, count < 0x7fffffff ? count : 0x7fffffff, 0); }
