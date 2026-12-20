// SPDX-License-Identifier: GPL-3.0-only

// Linux's system calls, on Linux for ARM. Rattle's library speaks to x86-64 Linux, and so do the contracts of its
// programs. Nearly all calls differ from those in their number alone. The rest are after the lists: those that
// ARM lacks, as newer ones took their place, and those with other flags or structs.
//
// A call gives what the kernel returns, which is an error's number below 0, as on x86-64.

#define _GNU_SOURCE
#include "rt.h"
#include <asm/unistd.h>
#include <errno.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>

#if !defined(__linux__) || !defined(__aarch64__)
#error "linux.c is the one for macOS"
#endif

// Those that the headers of a system from 2022 may lack. From 424 on, each has one number everywhere.
#ifndef __NR_epoll_pwait2
#define __NR_epoll_pwait2 441
#endif
#ifndef __NR_quotactl_fd
#define __NR_quotactl_fd 443
#endif
#ifndef __NR_landlock_create_ruleset
#define __NR_landlock_create_ruleset 444
#define __NR_landlock_add_rule 445
#define __NR_landlock_restrict_self 446
#endif
#ifndef __NR_cachestat
#define __NR_cachestat 451
#endif
#ifndef __NR_fchmodat2
#define __NR_fchmodat2 452
#endif
#ifndef __NR_statmount
#define __NR_statmount 457
#define __NR_listmount 458
#endif
#ifndef __NR_lsm_get_self_attr
#define __NR_lsm_get_self_attr 459
#define __NR_lsm_list_modules 461
#endif
#ifndef __NR_setxattrat
#define __NR_setxattrat 463
#define __NR_getxattrat 464
#define __NR_listxattrat 465
#define __NR_removexattrat 466
#endif
#ifndef __NR_file_getattr
#define __NR_file_getattr 468
#define __NR_file_setattr 469
#endif

static inline u64 call(u64 number, u64 a, u64 b, u64 c, u64 d, u64 e, u64 f) {
  register u64 x8 __asm__("x8") = number;
  register u64 x0 __asm__("x0") = a;
  register u64 x1 __asm__("x1") = b;
  register u64 x2 __asm__("x2") = c;
  register u64 x3 __asm__("x3") = d;
  register u64 x4 __asm__("x4") = e;
  register u64 x5 __asm__("x5") = f;
  __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory", "cc");
  return x0;
}

// ---- The same call under another number. Some names are one command of a call, which is then an argument.

#define AS0(name, of) u64 sys_##name(void) { return call(__NR_##of, 0, 0, 0, 0, 0, 0); }
#define AS1(name, of) u64 sys_##name(u64 a) { return call(__NR_##of, a, 0, 0, 0, 0, 0); }
#define AS2(name, of) u64 sys_##name(u64 a, u64 b) { return call(__NR_##of, a, b, 0, 0, 0, 0); }
#define AS3(name, of) u64 sys_##name(u64 a, u64 b, u64 c) { return call(__NR_##of, a, b, c, 0, 0, 0); }
#define AS4(name, of) u64 sys_##name(u64 a, u64 b, u64 c, u64 d) { return call(__NR_##of, a, b, c, d, 0, 0); }
#define AS5(name, of) \
  u64 sys_##name(u64 a, u64 b, u64 c, u64 d, u64 e) { return call(__NR_##of, a, b, c, d, e, 0); }
#define AS6(name, of) \
  u64 sys_##name(u64 a, u64 b, u64 c, u64 d, u64 e, u64 f) { return call(__NR_##of, a, b, c, d, e, f); }

// clang-format off
AS0(sync, sync) AS0(getuid, getuid) AS0(geteuid, geteuid) AS0(getgid, getgid) AS0(getegid, getegid)
AS0(getpid, getpid) AS0(gettid, gettid) AS0(getppid, getppid) AS0(setsid, setsid)

AS1(close, close) AS1(dup, dup) AS1(fsync, fsync) AS1(fdatasync, fdatasync)
AS1(syncfs, syncfs) AS1(chdir, chdir) AS1(fchdir, fchdir) AS1(chroot, chroot) AS1(umask, umask)
AS1(epoll_create1, epoll_create1) AS1(inotify_init1, inotify_init1) AS1(uname, uname) AS1(times, times)
AS1(getpgid, getpgid) AS1(getsid, getsid) AS1(sched_getscheduler, sched_getscheduler)
AS1(sched_get_priority_max, sched_get_priority_max) AS1(sched_get_priority_min, sched_get_priority_min)
AS1(syslog_size_buffer, syslog) AS1(adjtimex, adjtimex) AS1(mq_unlink, mq_unlink) AS1(prctl_get_dumpable, prctl)

AS2(statfs, statfs) AS2(fstatfs, fstatfs) AS2(getcwd, getcwd) AS2(truncate, truncate) AS2(ftruncate, ftruncate)
AS2(fchmod, fchmod) AS2(removexattr, removexattr) AS2(lremovexattr, lremovexattr) AS2(fremovexattr, fremovexattr)
AS2(eventfd2, eventfd2) AS2(memfd_create, memfd_create) AS2(pidfd_open, pidfd_open)
AS2(inotify_rm_watch, inotify_rm_watch) AS2(timerfd_create, timerfd_create) AS2(timerfd_gettime, timerfd_gettime)
AS2(listen, listen) AS2(shutdown, shutdown) AS2(clock_getres, clock_getres) AS2(gettimeofday, gettimeofday)
AS2(getcpu, getcpu) AS2(getrusage, getrusage) AS2(capget, capget) AS2(getgroups, getgroups)
AS2(getpriority, getpriority) AS2(ioprio_get, ioprio_get) AS2(sched_getparam, sched_getparam)
AS2(sched_rr_get_interval, sched_rr_get_interval) AS2(landlock_restrict_self, landlock_restrict_self)
AS2(capset, capset) AS2(clock_settime, clock_settime) AS2(settimeofday, settimeofday)
AS2(clock_adjtime, clock_adjtime) AS2(sethostname, sethostname) AS2(setdomainname, setdomainname)
AS2(msgget, msgget) AS2(msgctl_rmid, msgctl) AS2(flock, flock) AS2(fcntl_getfd, fcntl)
AS2(fcntl_getpipe_sz, fcntl) AS2(fcntl_get_seals, fcntl) AS2(nanosleep, nanosleep) AS2(prctl_set_dumpable, prctl)
AS2(prctl_get_name, prctl) AS2(prctl_set_name, prctl)

AS3(read, read) AS3(write, write) AS3(readv, readv) AS3(writev, writev) AS3(lseek, lseek) AS3(dup3, dup3)
AS3(recvmsg, recvmsg) AS3(sendmsg, sendmsg) AS3(close_range_cloexec, close_range) AS3(faccessat, faccessat)
AS3(listxattr, listxattr) AS3(llistxattr, llistxattr) AS3(flistxattr, flistxattr) AS3(getdents64, getdents64)
AS3(unlinkat, unlinkat) AS3(mkdirat, mkdirat) AS3(symlinkat, symlinkat) AS3(fchmodat, fchmodat)
AS3(fchown, fchown) AS3(readahead, readahead) AS3(landlock_create_ruleset, landlock_create_ruleset)
AS3(inotify_add_watch, inotify_add_watch) AS3(epoll_ctl_del, epoll_ctl) AS3(bind, bind) AS3(connect, connect)
AS3(socket, socket) AS3(accept, accept) AS3(getsockname, getsockname) AS3(getpeername, getpeername)
AS3(getrandom, getrandom) AS3(getresuid, getresuid) AS3(getresgid, getresgid)
AS3(lsm_list_modules, lsm_list_modules) AS3(sched_getaffinity, sched_getaffinity) AS3(syslog_read_all, syslog)
AS3(setpriority, setpriority) AS3(semop, semop) AS3(mq_getsetattr, mq_getsetattr) AS3(semctl_rmid, semctl)
AS3(semctl_getval, semctl) AS3(msgctl_stat, msgctl) AS3(keyctl_get_keyring_id, keyctl) AS3(fcntl_dupfd, fcntl)
AS3(fcntl_setfd, fcntl) AS3(fcntl_getlk, fcntl) AS3(fcntl_setlk, fcntl) AS3(fcntl_setlkw, fcntl)
AS3(fcntl_ofd_getlk, fcntl) AS3(fcntl_ofd_setlk, fcntl) AS3(fcntl_ofd_setlkw, fcntl) AS3(fcntl_dupfd_cloexec, fcntl)
AS3(fcntl_setpipe_sz, fcntl) AS3(fcntl_add_seals, fcntl) AS3(ioctl_tcgets, ioctl) AS3(ioctl_tiocgwinsz, ioctl)
AS3(ioctl_fionread, ioctl) AS3(ioctl_tiocoutq, ioctl) AS3(ioctl_fionbio, ioctl) AS3(ioctl_ficlone, ioctl)

AS4(pread64, pread64) AS4(pwrite64, pwrite64) AS4(preadv, preadv) AS4(pwritev, pwritev) AS4(sendfile, sendfile)
AS4(tee, tee) AS4(faccessat2, faccessat2) AS4(readlinkat, readlinkat) AS4(cachestat, cachestat)
AS4(getxattr, getxattr) AS4(lgetxattr, lgetxattr) AS4(fgetxattr, fgetxattr) AS4(renameat, renameat)
AS4(mknodat, mknodat) AS4(fallocate, fallocate) AS4(fchmodat2, fchmodat2) AS4(removexattrat, removexattrat)
AS4(utimensat, utimensat) AS4(sync_file_range, sync_file_range) AS4(fadvise64, fadvise64)
AS4(timerfd_settime, timerfd_settime) AS4(rt_sigprocmask_block, rt_sigprocmask) AS4(signalfd4, signalfd4)
AS4(socketpair, socketpair) AS4(accept4_no_address, accept4) AS4(accept4, accept4) AS4(sched_getattr, sched_getattr)
AS4(quotactl_get_user, quotactl) AS4(quotactl_fd_get_user, quotactl_fd)
AS4(landlock_add_rule_path_beneath, landlock_add_rule) AS4(landlock_add_rule_net_port, landlock_add_rule)
AS4(semtimedop, semtimedop) AS4(semctl_setval, semctl) AS4(keyctl_read, keyctl)
AS4(clock_nanosleep, clock_nanosleep) AS4(ppoll, ppoll) AS4(prlimit64, prlimit64)

AS5(statx, statx) AS5(file_getattr, file_getattr) AS5(file_setattr, file_setattr) AS5(listxattrat, listxattrat)
AS5(renameat2, renameat2) AS5(linkat, linkat) AS5(fchownat, fchownat) AS5(setxattr, setxattr)
AS5(lsetxattr, lsetxattr) AS5(fsetxattr, fsetxattr) AS5(recvfrom_no_address, recvfrom)
AS5(lsm_get_self_attr, lsm_get_self_attr) AS5(statmount, statmount) AS5(listmount, listmount) AS5(kcmp_file, kcmp)
AS5(msgsnd, msgsnd) AS5(mq_timedsend, mq_timedsend) AS5(mq_timedreceive, mq_timedreceive)
AS5(prctl_set_no_new_privs, prctl) AS5(prctl_get_no_new_privs, prctl)

AS6(preadv2, preadv2) AS6(pwritev2, pwritev2) AS6(copy_file_range, copy_file_range) AS6(splice, splice)
AS6(name_to_handle_at, name_to_handle_at) AS6(getxattrat, getxattrat) AS6(setxattrat, setxattrat)
AS6(recvfrom, recvfrom) AS6(sendto, sendto) AS6(msgrcv, msgrcv) AS6(pselect6, pselect6)

// The level and the name of an option are arguments too.
#define SET(name) AS5(setsockopt_##name, setsockopt)
#define GET(name) AS5(getsockopt_##name, getsockopt)
#define BOTH(name) SET(name) GET(name)
BOTH(reuseaddr) BOTH(broadcast) BOTH(keepalive) BOTH(rcvtimeo) BOTH(sndtimeo) BOTH(nodelay) BOTH(sndbuf) BOTH(rcvbuf)
BOTH(linger) BOTH(reuseport) BOTH(keepidle) BOTH(keepintvl) BOTH(keepcnt) BOTH(quickack) BOTH(user_timeout)
BOTH(rto_max_ms) BOTH(rto_min_us) BOTH(ip_ttl) BOTH(ip_multicast_ttl) BOTH(ip_multicast_loop)
BOTH(ipv6_unicast_hops) BOTH(ipv6_multicast_hops) BOTH(ipv6_multicast_loop) BOTH(ipv6_v6only)
SET(ip_add_membership) SET(ip_drop_membership) SET(ipv6_add_membership) SET(ipv6_drop_membership)
GET(type) GET(error) GET(peercred) GET(tcp_info)
// clang-format on

_Noreturn u64 sys_exit_group(u64 status) { rt_exit((u8)status); }

// A panic's message.
u64 sys_report(u64 text, u64 size) { return sys_write(2, text, size); }

// libc asks the vDSO, which takes no system call.
u64 sys_clock_gettime(u64 clock, u64 at) {
  return clock_gettime((clockid_t)clock, (struct timespec *)at) ? -(u64)errno : 0;
}

// ---- Calls that ARM lacks

enum { NO_FOLLOW = 0x100, REMOVE_FOLDER = 0x200 };
static const u64 HERE = -100;  // AT_FDCWD

u64 sys_access(u64 path, u64 mode) { return sys_faccessat(HERE, path, mode); }
u64 sys_readlink(u64 path, u64 at, u64 size) { return sys_readlinkat(HERE, path, at, size); }
u64 sys_rename(u64 from, u64 to) { return sys_renameat(HERE, from, HERE, to); }
u64 sys_unlink(u64 path) { return sys_unlinkat(HERE, path, 0); }
u64 sys_rmdir(u64 path) { return sys_unlinkat(HERE, path, REMOVE_FOLDER); }
u64 sys_mkdir(u64 path, u64 mode) { return sys_mkdirat(HERE, path, mode); }
u64 sys_mknod(u64 path, u64 mode, u64 device) { return sys_mknodat(HERE, path, mode, device); }
u64 sys_link(u64 from, u64 to) { return sys_linkat(HERE, from, HERE, to, 0); }
u64 sys_symlink(u64 target, u64 path) { return sys_symlinkat(target, HERE, path); }
u64 sys_chmod(u64 path, u64 mode) { return sys_fchmodat(HERE, path, mode); }
u64 sys_chown(u64 path, u64 user, u64 group) { return sys_fchownat(HERE, path, user, group, 0); }
u64 sys_lchown(u64 path, u64 user, u64 group) { return sys_fchownat(HERE, path, user, group, NO_FOLLOW); }

u64 sys_getpgrp(void) { return sys_getpgid(0); }
u64 sys_eventfd(u64 count) { return sys_eventfd2(count, 0); }
u64 sys_inotify_init(void) { return sys_inotify_init1(0); }
u64 sys_epoll_create(u64 size) { return (i32)size <= 0 ? -(u64)EINVAL : sys_epoll_create1(0); }

u64 sys_dup2(u64 from, u64 to) {
  if ((u32)from != (u32)to) return sys_dup3(from, to, 0);
  u64 flags = call(__NR_fcntl, from, 1, 0, 0, 0, 0);  // F_GETFD
  return (i64)flags < 0 ? flags : (u32)to;
}

struct moment { i64 seconds, rest; };
enum { COARSE_REAL_TIME = 5 };

u64 sys_time(u64 at) {
  struct moment now;
  u64 failure = sys_clock_gettime(COARSE_REAL_TIME, (u64)&now);
  if (failure) return failure;
  if (at) *(i64 *)at = now.seconds;
  return now.seconds;
}

u64 sys_utime(u64 path, u64 times) {
  if (!times) return sys_utimensat(HERE, path, 0, 0);
  const i64 *seconds = (const i64 *)times;
  struct moment both[2] = {{seconds[0], 0}, {seconds[1], 0}};
  return sys_utimensat(HERE, path, (u64)both, 0);
}
u64 sys_futimesat(u64 directory, u64 path, u64 times) {
  if (!times) return sys_utimensat(directory, path, 0, 0);
  struct moment both[2];
  memcpy(both, (const void *)times, sizeof both);
  for (int k = 0; k < 2; k++) {
    // Linux would take some larger numbers of nanoseconds as commands.
    if ((u64)both[k].rest >= 1000000) return -(u64)EINVAL;
    both[k].rest *= 1000;
  }
  return sys_utimensat(directory, path, (u64)both, 0);
}
u64 sys_utimes(u64 path, u64 times) { return sys_futimesat(HERE, path, times); }

u64 sys_poll(u64 list, u64 count, u64 milliseconds) {
  i32 time = (i32)milliseconds;
  struct moment wait = {time / 1000, time % 1000 * 1000000};
  return sys_ppoll(list, count, time < 0 ? 0 : (u64)&wait, 0);
}

u64 sys_select(u64 count, u64 readable, u64 writable, u64 special, u64 time) {
  if (!time) return sys_pselect6(count, readable, writable, special, 0, 0);
  struct moment *given = (struct moment *)time;
  struct moment wait = {given->seconds + given->rest / 1000000, given->rest % 1000000 * 1000};
  u8 is_valid = wait.seconds >= 0 && wait.rest >= 0;
  u64 result = sys_pselect6(count, readable, writable, special, (u64)&wait, 0);
  // Linux tells how much of the time is left.
  if (is_valid) *given = (struct moment){wait.seconds, wait.rest / 1000};
  return result;
}

// ---- Flags. On x86-64, the bits 14 to 17 are O_DIRECT, O_LARGEFILE, O_DIRECTORY and O_NOFOLLOW. On ARM, the last
// two come first. So this goes both ways.

static u64 other_flags(u64 flags) {
  return (flags & ~0x3c000ull) | (flags & 0x30000) >> 2 | (flags & 0xc000) << 2;
}

u64 sys_openat(u64 directory, u64 path, u64 flags, u64 mode) {
  return call(__NR_openat, directory, path, other_flags(flags), mode, 0, 0);
}
u64 sys_open(u64 path, u64 flags, u64 mode) { return sys_openat(HERE, path, flags, mode); }
u64 sys_openat2(u64 directory, u64 path, u64 how, u64 size) {
  // The struct starts with the flags, and a later Linux may know more fields.
  u64 own[512];
  if (how && size >= 24 && size <= sizeof own) {
    memcpy(own, (const void *)how, size);
    own[0] = other_flags(own[0]);
    how = (u64)own;
  }
  return call(__NR_openat2, directory, path, how, size, 0, 0);
}
u64 sys_pipe2(u64 ends, u64 flags) { return call(__NR_pipe2, ends, other_flags(flags), 0, 0, 0, 0); }
u64 sys_pipe(u64 ends) { return sys_pipe2(ends, 0); }
u64 sys_mq_open(u64 name, u64 flags, u64 mode, u64 settings) {
  return call(__NR_mq_open, name, other_flags(flags), mode, settings, 0, 0);
}
u64 sys_fcntl_getfl(u64 file, u64 command) {
  u64 flags = call(__NR_fcntl, file, command, 0, 0, 0, 0);
  return (i64)flags < 0 ? flags : other_flags(flags);
}

// ---- Structs

struct arm_stat {
  u64 device, inode;
  u32 mode, links, user, group;
  u64 special, gap;
  i64 size;
  i32 block_size, gap2;
  i64 blocks;
  i64 times[6];
  u32 unused[2];
};
struct x86_stat {
  u64 device, inode, links;
  u32 mode, user, group, gap;
  u64 special;
  i64 size, block_size, blocks;
  i64 times[6];
  i64 unused[3];
};
_Static_assert(sizeof(struct arm_stat) == 128 && sizeof(struct x86_stat) == 144, "Linux's stat");

static u64 give_status(u64 result, const struct arm_stat *it, u64 at) {
  if (result) return result;
  struct x86_stat out = {
      it->device, it->inode, it->links, it->mode, it->user, it->group, 0, it->special, it->size, it->block_size, it->blocks,
  };
  memcpy(out.times, it->times, sizeof out.times);
  memcpy((void *)at, &out, sizeof out);
  return 0;
}
u64 sys_newfstatat(u64 directory, u64 path, u64 at, u64 flags) {
  struct arm_stat it;
  return give_status(call(__NR_newfstatat, directory, path, (u64)&it, flags, 0, 0), &it, at);
}
u64 sys_stat(u64 path, u64 at) { return sys_newfstatat(HERE, path, at, 0); }
u64 sys_lstat(u64 path, u64 at) { return sys_newfstatat(HERE, path, at, NO_FOLLOW); }
u64 sys_fstat(u64 file, u64 at) {
  struct arm_stat it;
  return give_status(call(__NR_fstat, file, (u64)&it, 0, 0, 0, 0), &it, at);
}

// The older call's entries are as long as the newer one's, but have the file's type at their end, not before its name.
u64 sys_getdents(u64 file, u64 at, u64 size) {
  u64 bytes = sys_getdents64(file, at, size);
  if ((i64)bytes < 0) return bytes;
  enum { LENGTH = 16, TYPE = 18 };
  for (u8 *entry = (u8 *)at; entry < (u8 *)at + bytes;) {
    u64 length = load_u16(entry + LENGTH);
    u8 type = entry[TYPE];
    memmove(entry + TYPE, entry + TYPE + 1, length - TYPE - 1);
    entry[length - 1] = type;
    entry += length;
  }
  return bytes;
}

// x86-64 packs an event into 12 bytes.
struct arm_event { u32 events, gap; u64 data; };
struct __attribute__((packed)) x86_event { u32 events; u64 data; };

static u64 change_event(u64 events, u64 command, u64 file, u64 at) {
  struct arm_event it = {0};
  if (at) {
    struct x86_event given;
    memcpy(&given, (const void *)at, sizeof given);
    it.events = given.events;
    it.data = given.data;
  }
  return call(__NR_epoll_ctl, events, command, file, at ? (u64)&it : 0, 0, 0);
}
u64 sys_epoll_ctl_add(u64 events, u64 command, u64 file, u64 at) { return change_event(events, command, file, at); }
u64 sys_epoll_ctl_mod(u64 events, u64 command, u64 file, u64 at) { return change_event(events, command, file, at); }

static u64 await_events(u64 number, u64 events, u64 at, u64 most, u64 time, u64 mask) {
  enum { FEW = 64, MANY = 1 << 16 };
  struct arm_event few[FEW], *found = few;
  i32 count = (i32)most;
  if (count <= 0 || count > 0x7fffffff / (i32)sizeof(struct x86_event)) return -(u64)EINVAL;
  // A call may give fewer events than there are, and the next one gives the others.
  u64 room = count < MANY ? count : MANY;
  if (room > FEW) {
    found = mmap(0, room * sizeof *found, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (found == MAP_FAILED) found = few, room = FEW;
  }
  u64 result = call(number, events, (u64)found, room, time, mask, 0);
  for (u64 k = 0; (i64)result > 0 && k < result; k++) {
    struct x86_event it = {found[k].events, found[k].data};
    memcpy((struct x86_event *)at + k, &it, sizeof it);
  }
  if (found != few) munmap(found, room * sizeof *found);
  return result;
}
u64 sys_epoll_wait(u64 events, u64 at, u64 most, u64 milliseconds) {
  return await_events(__NR_epoll_pwait, events, at, most, milliseconds, 0);
}
// The library gives no size for the mask, as for ppoll, so it has to be null.
u64 sys_epoll_pwait(u64 events, u64 at, u64 most, u64 milliseconds, u64 mask) {
  return await_events(__NR_epoll_pwait, events, at, most, milliseconds, mask);
}
u64 sys_epoll_pwait2(u64 events, u64 at, u64 most, u64 time, u64 mask) {
  return await_events(__NR_epoll_pwait2, events, at, most, time, mask);
}

u64 sys_semctl_stat(u64 set, u64 number, u64 command, u64 at) {
  struct { u64 permissions[6], used, changed, count, unused[2]; } it;
  u64 result = call(__NR_semctl, set, number, command, (u64)&it, 0, 0);
  if ((i64)result < 0) return result;
  u64 out[13] = {[6] = it.used, [8] = it.changed, [10] = it.count};
  memcpy(out, it.permissions, sizeof it.permissions);
  memcpy((void *)at, out, sizeof out);
  return result;
}
