// SPDX-License-Identifier: GPL-3.0-only

// Linux's system calls, on macOS. Rattle's library speaks to x86-64 Linux, and so do the contracts of its
// programs. So these take Linux's flags and structs, and give Linux's errors. mirc gives a program a weak
// version of each call that it names, which fails with ENOSYS, for those that this lacks.

#define _DARWIN_C_SOURCE
#include "rt.h"
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/attr.h>
#include <sys/ioctl.h>
#include <sys/random.h>
#include <sys/resource.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/stdio.h>
#include <sys/sysctl.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/utsname.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#ifndef F_OFD_SETLK
#define F_OFD_SETLK 90
#define F_OFD_SETLKW 91
#define F_OFD_GETLK 92
#endif

// What both `getdirentries` and `readdir` call.
ssize_t __getdirentries64(int file, void *buffer, size_t size, off_t *base);

// ---- Errors

enum { L_EPERM = 1, L_EBADF = 9, L_EFAULT = 14, L_EINVAL = 22, L_ENOSYS = 38, L_ENOENT = 2, L_ENOMEM = 12, L_EBUSY = 16,
       L_EEXIST = 17, L_ENOTDIR = 20, L_EISDIR = 21, L_ENOTEMPTY = 39, L_ERANGE = 34, L_EOPNOTSUPP = 95 };

static const u8 linux_errors[] = {
    [EDEADLK] = 35, [EAGAIN] = 11, [EINPROGRESS] = 115, [EALREADY] = 114, [ENOTSOCK] = 88,
    [EDESTADDRREQ] = 89, [EMSGSIZE] = 90, [EPROTOTYPE] = 91, [ENOPROTOOPT] = 92, [EPROTONOSUPPORT] = 93,
    [ESOCKTNOSUPPORT] = 94, [ENOTSUP] = 95, [EPFNOSUPPORT] = 96, [EAFNOSUPPORT] = 97, [EADDRINUSE] = 98,
    [EADDRNOTAVAIL] = 99, [ENETDOWN] = 100, [ENETUNREACH] = 101, [ENETRESET] = 102, [ECONNABORTED] = 103,
    [ECONNRESET] = 104, [ENOBUFS] = 105, [EISCONN] = 106, [ENOTCONN] = 107, [ESHUTDOWN] = 108,
    [ETOOMANYREFS] = 109, [ETIMEDOUT] = 110, [ECONNREFUSED] = 111, [ELOOP] = 40, [ENAMETOOLONG] = 36,
    [EHOSTDOWN] = 112, [EHOSTUNREACH] = 113, [ENOTEMPTY] = 39, [EUSERS] = 87, [EDQUOT] = 122, [ESTALE] = 116,
    [EREMOTE] = 66, [ENOLCK] = 37, [ENOSYS] = 38, [EOVERFLOW] = 75, [ECANCELED] = 125, [EIDRM] = 43,
    [ENOMSG] = 42, [EILSEQ] = 84, [ENOATTR] = 61, [EBADMSG] = 74, [EMULTIHOP] = 72, [ENODATA] = 61,
    [ENOLINK] = 67, [ENOSR] = 63, [ENOSTR] = 60, [EPROTO] = 71, [ETIME] = 62, [EOPNOTSUPP] = 95,
    [ENOTRECOVERABLE] = 131, [EOWNERDEAD] = 130,
};

static u64 to_linux_error(int error) {
  if (error < (int)sizeof linux_errors && linux_errors[error]) return linux_errors[error];
  return error <= 34 ? error : L_EINVAL;
}

static u64 fail(u64 error) { return -error; }
static u64 failed(void) { return fail(to_linux_error(errno)); }
static u64 done(i64 result) { return result < 0 ? failed() : (u64)result; }

// ---- Reading and writing

// No call on Linux moves more bytes than this, and macOS refuses a size above INT_MAX.
static u64 at_most(u64 size) { return size < 0x7ffff000 ? size : 0x7ffff000; }

u64 sys_read(u64 file, u64 at, u64 size) { return done(read((int)file, (void *)at, at_most(size))); }
u64 sys_write(u64 file, u64 at, u64 size) { return done(write((int)file, (void *)at, at_most(size))); }
u64 sys_pread64(u64 file, u64 at, u64 size, u64 offset) {
  return done(pread((int)file, (void *)at, at_most(size), offset));
}
u64 sys_pwrite64(u64 file, u64 at, u64 size, u64 offset) {
  return done(pwrite((int)file, (void *)at, at_most(size), offset));
}
// Linux takes an empty list, and of a list with too many bytes it takes what it can. macOS refuses both, so
// this gives how many of the buffers macOS can take, or 0 if that is none. A lone buffer then goes another way.
static int buffers_of(const struct iovec *list, u64 count) {
  u64 total = 0;
  if (count > 1024) return (int)(count < INT_MAX ? count : INT_MAX);
  for (u64 k = 0; k < count; k++)
    if ((total += list[k].iov_len) > INT_MAX) return (int)k;
  return (int)count;
}
#define VECTORED(name, one, type, ...)                                                    \
  const struct iovec *all = (const struct iovec *)list;                                   \
  if (!count) return fcntl((int)file, F_GETFL) < 0 ? fail(L_EBADF) : 0;                   \
  int buffers = buffers_of(all, count);                                                   \
  if (!buffers) return done(one((int)file, (type)all->iov_base, INT_MAX, ##__VA_ARGS__)); \
  return done(name((int)file, all, buffers, ##__VA_ARGS__));
u64 sys_readv(u64 file, u64 list, u64 count) { VECTORED(readv, read, void *) }
u64 sys_writev(u64 file, u64 list, u64 count) { VECTORED(writev, write, const void *) }
u64 sys_preadv(u64 file, u64 list, u64 count, u64 offset) { VECTORED(preadv, pread, void *, offset) }
u64 sys_pwritev(u64 file, u64 list, u64 count, u64 offset) { VECTORED(pwritev, pwrite, const void *, offset) }

// The flags of one call. The first only asks for speed.
enum { RWF_HIPRI = 1, RWF_DSYNC = 2, RWF_SYNC = 4, RWF_APPEND = 16 };
u64 sys_fsync(u64 file);

u64 sys_preadv2(u64 file, u64 list, u64 count, u64 offset, u64 zero, u64 flags) {
  if ((u32)flags & ~RWF_HIPRI) return fail(L_EOPNOTSUPP);
  return offset == (u64)-1 ? sys_readv(file, list, count) : sys_preadv(file, list, count, offset);
}
u64 sys_pwritev2(u64 file, u64 list, u64 count, u64 offset, u64 zero, u64 flags) {
  if ((u32)flags & ~(RWF_HIPRI | RWF_DSYNC | RWF_SYNC | RWF_APPEND)) return fail(L_EOPNOTSUPP);
  u64 result;
  if (flags & RWF_APPEND) {
    // Only this process's appends are kept apart. Another's may take the same place.
    static pthread_mutex_t appending = PTHREAD_MUTEX_INITIALIZER;
    struct stat about;
    pthread_mutex_lock(&appending);
    if (fstat((int)file, &about)) result = done(-1);
    else if (!S_ISREG(about.st_mode)) result = sys_writev(file, list, count);
    else {
      result = sys_pwritev(file, list, count, about.st_size);
      if (offset == (u64)-1 && (i64)result >= 0) lseek((int)file, about.st_size + (i64)result, SEEK_SET);
    }
    pthread_mutex_unlock(&appending);
  } else {
    result = offset == (u64)-1 ? sys_writev(file, list, count) : sys_pwritev(file, list, count, offset);
  }
  if ((i64)result > 0 && flags & (RWF_DSYNC | RWF_SYNC)) {
    u64 failure = sys_fsync(file);
    if (failure) return failure;
  }
  return result;
}

// A panic's message.
u64 sys_report(u64 text, u64 size) { return sys_write(2, text, size); }

u64 sys_lseek(u64 file, u64 offset, u64 origin) {
  // The last two have each other's numbers.
  static const int origins[] = {SEEK_SET, SEEK_CUR, SEEK_END, SEEK_DATA, SEEK_HOLE};
  if ((u32)origin > 4) return fail(L_EINVAL);
  return done(lseek((int)file, offset, origins[origin]));
}

u64 sys_close(u64 file) { return done(close((int)file)); }
// Only this empties the drive's own cache, as Linux's does. Some file systems lack it.
u64 sys_fsync(u64 file) { return fcntl((int)file, F_FULLFSYNC) < 0 ? done(fsync((int)file)) : 0; }
u64 sys_fdatasync(u64 file) { return sys_fsync(file); }
u64 sys_syncfs(u64 file) { return sys_fsync(file); }
u64 sys_sync(void) { sync(); return 0; }
u64 sys_ftruncate(u64 file, u64 size) { return done(ftruncate((int)file, size)); }
u64 sys_fadvise64(u64 file) { return fcntl((int)file, F_GETFD) < 0 ? failed() : 0; }
u64 sys_readahead(u64 file) { return sys_fadvise64(file); }

// ---- Descriptors

static u64 set_up(int file, u64 flags) {
  if (file >= 0 && flags & 02000000) fcntl(file, F_SETFD, FD_CLOEXEC);
  if (file >= 0 && flags & 04000) fcntl(file, F_SETFL, fcntl(file, F_GETFL) | O_NONBLOCK);
  return done(file);
}
u64 sys_dup(u64 file) { return done(dup((int)file)); }
u64 sys_dup2(u64 from, u64 to) { return done(dup2((int)from, (int)to)); }
u64 sys_dup3(u64 from, u64 to, u64 flags) {
  return (u32)from == (u32)to ? fail(L_EINVAL) : set_up(dup2((int)from, (int)to), flags);
}
u64 sys_pipe2(u64 ends, u64 flags) {
  int *both = (int *)ends;
  if (pipe(both) < 0) return failed();
  set_up(both[0], flags);
  set_up(both[1], flags);
  return 0;
}
u64 sys_pipe(u64 ends) { return sys_pipe2(ends, 0); }
u64 sys_fcntl_dupfd(u64 file, u64 command, u64 least) { return done(fcntl((int)file, F_DUPFD, (int)least)); }
u64 sys_fcntl_dupfd_cloexec(u64 file, u64 command, u64 least) {
  return done(fcntl((int)file, F_DUPFD_CLOEXEC, (int)least));
}
u64 sys_fcntl_getfd(u64 file) { return done(fcntl((int)file, F_GETFD)); }
u64 sys_fcntl_setfd(u64 file, u64 command, u64 flags) { return done(fcntl((int)file, F_SETFD, (int)flags)); }
u64 sys_fcntl_getfl(u64 file) {
  int flags = fcntl((int)file, F_GETFL);
  if (flags < 0) return failed();
  return (flags & O_ACCMODE) | (flags & O_APPEND ? 02000 : 0) | (flags & O_NONBLOCK ? 04000 : 0);
}
u64 sys_flock(u64 file, u64 operation) { return done(flock((int)file, (int)operation)); }

struct linux_flock { i16 type, whence; i64 start, size; i32 process; };
static u64 lock(u64 file, int command, u64 at) {
  static const i16 types[] = {F_RDLCK, F_WRLCK, F_UNLCK};
  struct linux_flock *it = (void *)at;
  if ((u16)it->type > 2) return fail(L_EINVAL);
  struct flock mine = {
      .l_start = it->start, .l_len = it->size, .l_pid = it->process, .l_type = types[it->type], .l_whence = it->whence};
  if (fcntl((int)file, command, &mine) < 0) return failed();
  if (command == F_GETLK || command == F_OFD_GETLK) {
    i16 type = mine.l_type == F_RDLCK ? 0 : mine.l_type == F_WRLCK ? 1 : 2;
    *it = (struct linux_flock){type, mine.l_whence, mine.l_start, mine.l_len, mine.l_pid};
  }
  return 0;
}
u64 sys_fcntl_getlk(u64 file, u64 command, u64 at) { return lock(file, F_GETLK, at); }
u64 sys_fcntl_setlk(u64 file, u64 command, u64 at) { return lock(file, F_SETLK, at); }
u64 sys_fcntl_setlkw(u64 file, u64 command, u64 at) { return lock(file, F_SETLKW, at); }
u64 sys_fcntl_ofd_getlk(u64 file, u64 command, u64 at) { return lock(file, F_OFD_GETLK, at); }
u64 sys_fcntl_ofd_setlk(u64 file, u64 command, u64 at) { return lock(file, F_OFD_SETLK, at); }
u64 sys_fcntl_ofd_setlkw(u64 file, u64 command, u64 at) { return lock(file, F_OFD_SETLKW, at); }

// Whether it is a terminal is all that the answer tells. The settings stay zero.
u64 sys_ioctl_tcgets(u64 file, u64 request, u64 settings) {
  struct termios mine;
  if (tcgetattr((int)file, &mine) < 0) return failed();
  memset((void *)settings, 0, 36);
  return 0;
}
u64 sys_ioctl_tiocgwinsz(u64 file, u64 request, u64 size) { return done(ioctl((int)file, TIOCGWINSZ, (void *)size)); }
u64 sys_ioctl_fionread(u64 file, u64 request, u64 count) { return done(ioctl((int)file, FIONREAD, (void *)count)); }
u64 sys_ioctl_tiocoutq(u64 file, u64 request, u64 count) {
  // For a socket, these are the bytes that the other side doesn't have yet.
  u32 size = 4;
  if (!getsockopt((int)file, SOL_SOCKET, SO_NWRITE, (void *)count, &size)) return 0;
  return done(ioctl((int)file, TIOCOUTQ, (void *)count));
}
u64 sys_ioctl_fionbio(u64 file, u64 request, u64 flag) { return done(ioctl((int)file, FIONBIO, (void *)flag)); }

// ---- Files by name

static int folder(u64 directory) { return (int)directory == -100 ? AT_FDCWD : (int)directory; }

enum { NO_FOLLOW = 0x100, EMPTY_PATH = 0x1000 };

static int at_flags(u64 flags) {
  return (flags & NO_FOLLOW ? AT_SYMLINK_NOFOLLOW : 0) | (flags & 0x400 ? AT_SYMLINK_FOLLOW : 0);
}

// Where a path leads, for a call that takes a folder and a path.
struct place {
  int folder, opened;
  char *path;
  // Of the path's end, which only `find_end` reads: whether it had slashes, and if it is `.`, `..` or `/`,
  // the error that Linux has for removing that folder.
  int has_slash, is_dots;
  char own[PATH_MAX];
};

static void leave(struct place *it) {
  int error = errno;
  if (it->opened >= 0) close(it->opened);
  errno = error;
}
#define PLACE(name) \
  __attribute__((cleanup(leave))) struct place name; \
  name.opened = -1

// Linux takes paths of up to 4,095 bytes, and macOS of 1,023, so this opens the folders along a longer one.
static int find(struct place *it, u64 directory, u64 path) {
  it->folder = folder(directory);
  it->path = (char *)path;
  if (!path) return errno = EFAULT, -1;
  if (strnlen(it->path, PATH_MAX) < PATH_MAX) return 0;
  if (strnlen(it->path, 4096) == 4096) return errno = ENAMETOOLONG, -1;
  do {
    u64 cut = PATH_MAX - 1;
    while (cut && it->path[cut] != '/') cut--;
    if (!cut) return errno = ENAMETOOLONG, -1;
    memcpy(it->own, it->path, cut);
    it->own[cut] = 0;
    int next = openat(it->folder, it->own, O_SEARCH | O_DIRECTORY | O_CLOEXEC);
    if (next < 0) return -1;
    leave(it);
    it->folder = it->opened = next;
    it->path += cut;
    while (*it->path == '/') it->path++;
    if (!*it->path) it->path = ".";
  } while (strnlen(it->path, PATH_MAX) == PATH_MAX);
  return 0;
}

static int is_empty(u64 path) { return path && !*(char *)path; }

static int status_at(struct place *it, struct stat *mine, int flags) { return fstatat(it->folder, it->path, mine, flags); }

// Finds a path whose last name a call makes, moves or removes. The two systems differ in what slashes after it
// mean, so this takes them off. It fails unless the folder of that name exists, which Linux looks at first.
static int find_end(struct place *it, u64 directory, u64 path) {
  struct stat mine;
  if (find(it, directory, path) < 0) return -1;
  u64 size = strlen(it->path), end = size;
  while (end > 1 && it->path[end - 1] == '/') end--;
  u64 start = end;
  while (start && it->path[start - 1] != '/') start--;
  char *name = it->path + start;
  it->has_slash = end < size;
  it->is_dots = !size || *name != '.' ? (size && start == end ? L_EBUSY : 0)
                : end - start == 1    ? L_EINVAL
                : end - start == 2 && name[1] == '.' ? L_ENOTEMPTY : 0;
  if (start) {
    char parent[PATH_MAX];
    memcpy(parent, it->path, start);
    parent[start] = 0;
    if (fstatat(it->folder, parent, &mine, 0) < 0) return -1;
  }
  if (it->has_slash) {
    memmove(it->own, it->path, end);
    it->own[end] = 0;
    it->path = it->own;
  }
  return 0;
}

// The kind of file at a place, or 0 if there is none.
static u32 kind_at(struct place *it) {
  struct stat mine;
  return status_at(it, &mine, AT_SYMLINK_NOFOLLOW) < 0 ? 0 : mine.st_mode & S_IFMT;
}

u64 sys_openat(u64 directory, u64 path, u64 flags, u64 mode) {
  static const int pairs[][2] = {
      {0100, O_CREAT}, {0200, O_EXCL}, {0400, O_NOCTTY}, {01000, O_TRUNC}, {02000, O_APPEND}, {04000, O_NONBLOCK},
      {010000, O_DSYNC}, {04000000, O_SYNC}, {0200000, O_DIRECTORY}, {0400000, O_NOFOLLOW}, {02000000, O_CLOEXEC},
  };
  if (flags & 020000000) return fail(L_EOPNOTSUPP);  // O_TMPFILE
  int mine = (int)flags & 3;
  for (u64 k = 0; k < sizeof pairs / sizeof *pairs; k++)
    if (flags & pairs[k][0]) mine |= pairs[k][1];
  // O_PATH, which opens even a link itself.
  if (flags & 010000000) mine = O_EVTONLY | (mine & (O_DIRECTORY | O_CLOEXEC)) | (mine & O_NOFOLLOW ? O_SYMLINK : 0);
  PLACE(at);
  if (find(&at, directory, path) < 0) return failed();
  if (!(mine & O_CREAT)) return done(openat(at.folder, at.path, mine));
  // Linux makes no file for a name with a slash after it, and opens no folder with this flag.
  u64 size = strlen(at.path);
  if (size && at.path[size - 1] == '/') {
    PLACE(end);
    if (find_end(&end, directory, path) < 0) return failed();
    return fail(end.is_dots && mine & O_EXCL ? L_EEXIST : L_EISDIR);
  }
  int file = openat(at.folder, at.path, mine, (int)mode);
  struct stat made;
  if (file < 0 || fstat(file, &made) < 0 || !S_ISDIR(made.st_mode)) return done(file);
  close(file);
  return fail(L_EISDIR);
}
u64 sys_open(u64 path, u64 flags, u64 mode) { return sys_openat(-100, path, flags, mode); }
u64 sys_truncate(u64 path, u64 size) {
  if (strnlen((char *)path, PATH_MAX) < PATH_MAX) return done(truncate((char *)path, size));
  u64 file = sys_openat(-100, path, O_WRONLY, 0);
  if ((i64)file < 0) return file;
  u64 result = done(ftruncate((int)file, size));
  close((int)file);
  return result;
}

static u64 device(dev_t it) {
  u64 major = (u32)major(it), minor = (u32)minor(it);
  return (major & 0xfff) << 8 | (minor & 0xff) | (minor & ~0xffull) << 12 | (major & ~0xfffull) << 32;
}

struct linux_stat {
  u64 device, inode, links;
  u32 mode, user, group, gap;
  u64 special;
  i64 size, block_size, blocks;
  i64 times[6];
  i64 unused[3];
};
_Static_assert(sizeof(struct linux_stat) == 144, "Linux's stat on x86-64");

static u64 give_status(int result, const struct stat *mine, u64 at) {
  if (result < 0) return failed();
  *(struct linux_stat *)at = (struct linux_stat){
      .device = device(mine->st_dev), .inode = mine->st_ino, .links = mine->st_nlink, .mode = mine->st_mode,
      .user = mine->st_uid, .group = mine->st_gid, .special = device(mine->st_rdev), .size = mine->st_size,
      .block_size = mine->st_blksize, .blocks = mine->st_blocks,
      .times = {mine->st_atimespec.tv_sec, mine->st_atimespec.tv_nsec, mine->st_mtimespec.tv_sec,
                mine->st_mtimespec.tv_nsec, mine->st_ctimespec.tv_sec, mine->st_ctimespec.tv_nsec}};
  return 0;
}

static int status_of(u64 directory, u64 path, u64 flags, struct stat *mine) {
  if (!*(char *)path && flags & EMPTY_PATH)
    return (int)directory == -100 ? stat(".", mine) : fstat((int)directory, mine);
  PLACE(at);
  return find(&at, directory, path) < 0 ? -1 : status_at(&at, mine, at_flags(flags));
}
u64 sys_fstat(u64 file, u64 at) { struct stat mine; return give_status(fstat((int)file, &mine), &mine, at); }
u64 sys_newfstatat(u64 directory, u64 path, u64 at, u64 flags) {
  struct stat mine;
  return give_status(status_of(directory, path, flags, &mine), &mine, at);
}
u64 sys_stat(u64 path, u64 at) { return sys_newfstatat(-100, path, at, 0); }
u64 sys_lstat(u64 path, u64 at) { return sys_newfstatat(-100, path, at, NO_FOLLOW); }

struct linux_time { i64 seconds; u32 nanoseconds, gap; };
struct linux_statx {
  u32 mask, block_size;
  u64 attributes;
  u32 links, user, group;
  u16 mode, gap;
  u64 inode, size, blocks, known_attributes;
  struct linux_time read, born, changed, written;
  u32 special[2], device[2];
  u64 unused[14];
};
_Static_assert(sizeof(struct linux_statx) == 256, "Linux's statx");

static struct linux_time moment(struct timespec it) { return (struct linux_time){it.tv_sec, (u32)it.tv_nsec}; }
u64 sys_statx(u64 directory, u64 path, u64 flags, u64 mask, u64 at) {
  struct stat mine;
  if (status_of(directory, path, flags, &mine) < 0) return failed();
  *(struct linux_statx *)at = (struct linux_statx){
      .mask = 0xfff, .block_size = mine.st_blksize, .links = mine.st_nlink, .user = mine.st_uid, .group = mine.st_gid,
      .mode = mine.st_mode, .inode = mine.st_ino, .size = mine.st_size, .blocks = mine.st_blocks,
      .read = moment(mine.st_atimespec), .born = moment(mine.st_birthtimespec),
      .changed = moment(mine.st_ctimespec), .written = moment(mine.st_mtimespec),
      .special = {major(mine.st_rdev), minor(mine.st_rdev)}, .device = {major(mine.st_dev), minor(mine.st_dev)}};
  return 0;
}

u64 sys_faccessat2(u64 directory, u64 path, u64 mode, u64 flags) {
  PLACE(at);
  if (find(&at, directory, path) < 0) return failed();
  return done(faccessat(at.folder, at.path, (int)mode, at_flags(flags) | (flags & 0x200 ? AT_EACCESS : 0)));
}
u64 sys_faccessat(u64 directory, u64 path, u64 mode) { return sys_faccessat2(directory, path, mode, 0); }
u64 sys_access(u64 path, u64 mode) { return sys_faccessat2(-100, path, mode, 0); }

// The program's own file has a link there.
static i64 own_path(char *buffer, u64 size);
u64 sys_readlinkat(u64 directory, u64 path, u64 buffer, u64 size) {
  if (!(u32)size) return fail(L_EINVAL);
  if (!strcmp((char *)path, "/proc/self/exe")) return own_path((char *)buffer, (u32)size);
  PLACE(at);
  if (find(&at, directory, path) < 0) return failed();
  return done(readlinkat(at.folder, at.path, (char *)buffer, (u32)size));
}
u64 sys_readlink(u64 path, u64 buffer, u64 size) { return sys_readlinkat(-100, path, buffer, size); }
int _NSGetExecutablePath(char *buffer, u32 *size);
static i64 own_path(char *buffer, u64 size) {
  char path[4096], whole[PATH_MAX];
  u32 room = sizeof path;
  if (_NSGetExecutablePath(path, &room) || !realpath(path, whole)) return failed();
  u64 length = strlen(whole);
  if (length > size) length = size;
  memcpy(buffer, whole, length);
  return length;
}

u64 sys_getcwd(u64 buffer, u64 size) {
  char path[4096];
  if (!getcwd(path, sizeof path)) return failed();
  u64 length = strlen(path) + 1;
  if (length > size) return fail(L_ERANGE);
  memcpy((void *)buffer, path, length);
  return length;
}

// Each entry loses two bytes, and moves to the front of the same buffer.
static u64 entries(u64 file, u64 at, u64 size, int is_old) {
  ptr buffer = (ptr)at;
  struct dirent next;
  for (;;) {
    off_t base, start = lseek((int)file, 0, SEEK_CUR);
    u64 header = offsetof(struct dirent, d_name);
    if (size >= header) memset(buffer, 0, header);
    i64 bytes = size < header ? 0 : __getdirentries64((int)file, buffer, (u32)size, &base);
    if (bytes < 0) return failed();
    if (!bytes || !((struct dirent *)buffer)->d_reclen) {
      // This is the end, or the next entry is too large for the buffer. For that, macOS 15 gives a size but no
      // entry, and goes on to the one after it.
      if (size >= sizeof next) return bytes ? fail(L_EINVAL) : 0;
      if (lseek((int)file, start, SEEK_SET) < 0) return failed();
      bytes = __getdirentries64((int)file, &next, sizeof next, &base);
      if (bytes <= 0) return done(bytes);
      return lseek((int)file, start, SEEK_SET) < 0 ? failed() : fail(L_EINVAL);
    }
    u64 to = 0;
    for (u64 from = 0; from < (u64)bytes;) {
      struct dirent *it = (struct dirent *)(buffer + from);
      u64 inode = it->d_ino, offset = it->d_seekoff, length = strnlen(it->d_name, it->d_namlen);
      u8 kind = it->d_type;
      from += it->d_reclen;
      // Such an entry was removed.
      if (!inode) continue;
      ptr entry = buffer + to;
      u16 whole = (u16)(19 + length + 1 + 7 & ~7ull);
      memmove(entry + (is_old ? 18 : 19), it->d_name, length);
      memcpy(entry, &inode, 8);
      memcpy(entry + 8, &offset, 8);
      memcpy(entry + 16, &whole, 2);
      if (!is_old) entry[18] = kind;
      memset(entry + (is_old ? 18 : 19) + length, 0, whole - (is_old ? 18 : 19) - length);
      if (is_old) entry[whole - 1] = kind;
      to += whole;
    }
    if (to) return to;
  }
}
u64 sys_getdents64(u64 file, u64 at, u64 size) { return entries(file, at, size, 0); }
u64 sys_getdents(u64 file, u64 at, u64 size) { return entries(file, at, size, 1); }

// Whether the second place, after `find_end`, is anywhere below the folder at the first.
static int is_below(struct place *above, struct place *it) {
  struct stat top, mine, last = {0};
  char parent[PATH_MAX] = ".";
  char *end = strrchr(it->path, '/');
  if (end) {
    memcpy(parent, it->path, end + 1 - it->path);
    parent[end + 1 - it->path] = 0;
  }
  if (status_at(above, &top, AT_SYMLINK_NOFOLLOW) < 0 || !S_ISDIR(top.st_mode)) return 0;
  int at = openat(it->folder, parent, O_SEARCH | O_DIRECTORY | O_CLOEXEC), is_found = 0;
  while (at >= 0 && !fstat(at, &mine)) {
    is_found = mine.st_dev == top.st_dev && mine.st_ino == top.st_ino;
    // The root is its own parent.
    if (is_found || (mine.st_dev == last.st_dev && mine.st_ino == last.st_ino)) break;
    last = mine;
    int next = openat(at, "..", O_SEARCH | O_DIRECTORY | O_CLOEXEC);
    close(at);
    at = next;
  }
  if (at >= 0) close(at);
  return is_found;
}

u64 sys_renameat2(u64 from_folder, u64 from, u64 to_folder, u64 to, u64 flags) {
  if ((u32)flags > 2) return fail(L_EINVAL);
  u32 mine = (u32)flags == 1 ? RENAME_EXCL : (u32)flags == 2 ? RENAME_SWAP : 0;
  PLACE(old);
  PLACE(new);
  if (find_end(&old, from_folder, from) < 0) return failed();
  if (is_empty(from) || is_empty(to)) return fail(L_ENOENT);
  if (find_end(&new, to_folder, to) < 0) return failed();
  if (old.is_dots) return fail(L_EBUSY);
  if (new.is_dots) return fail(mine == RENAME_EXCL ? L_EEXIST : L_EBUSY);
  u32 kind = kind_at(&old);
  if (!kind) return failed();
  // These are Linux's checks, in its order. macOS makes its own again, at the moment of the change.
  u32 other = mine || old.has_slash || new.has_slash ? kind_at(&new) : 0;
  if (mine == RENAME_SWAP && !other) return failed();
  if (mine == RENAME_EXCL && other) return fail(L_EEXIST);
  u64 error = fail(L_ENOTDIR);
  if (!(old.has_slash && kind != S_IFDIR) && !(new.has_slash && (mine == RENAME_SWAP ? other : kind) != S_IFDIR)) {
    if (!renameatx_np(old.folder, old.path, new.folder, new.path, mine)) return 0;
    error = failed();
  }
  if (is_below(&old, &new)) return fail(L_EINVAL);
  if (is_below(&new, &old)) return fail(mine == RENAME_SWAP ? L_EINVAL : L_ENOTEMPTY);
  return error;
}
u64 sys_renameat(u64 from_folder, u64 from, u64 to_folder, u64 to) {
  return sys_renameat2(from_folder, from, to_folder, to, 0);
}
u64 sys_rename(u64 from, u64 to) { return sys_renameat2(-100, from, -100, to, 0); }

u64 sys_unlinkat(u64 directory, u64 path, u64 flags) {
  PLACE(at);
  int is_folder = (flags & 0x200) != 0;
  if (find_end(&at, directory, path) < 0) return failed();
  if (at.is_dots) return fail(is_folder ? at.is_dots : L_EISDIR);
  if (!is_folder && !at.has_slash && !unlinkat(at.folder, at.path, 0)) return 0;
  u32 kind = kind_at(&at);
  if (!kind) return failed();
  if (kind == S_IFDIR && !is_folder) return fail(L_EISDIR);
  if (kind != S_IFDIR && (is_folder || at.has_slash)) return fail(L_ENOTDIR);
  return done(unlinkat(at.folder, at.path, is_folder ? AT_REMOVEDIR : 0));
}
u64 sys_unlink(u64 path) { return sys_unlinkat(-100, path, 0); }
u64 sys_rmdir(u64 path) { return sys_unlinkat(-100, path, 0x200); }

// Finds a name for something new. Gives 0, or an error.
static u64 find_new(struct place *it, u64 directory, u64 path, int is_folder) {
  if (is_empty(path)) return fail(L_ENOENT);
  if (find_end(it, directory, path) < 0) return failed();
  if (it->is_dots || kind_at(it)) return fail(L_EEXIST);
  return errno != ENOENT ? failed() : it->has_slash && !is_folder ? fail(L_ENOENT) : 0;
}
u64 sys_mkdirat(u64 directory, u64 path, u64 mode) {
  PLACE(at);
  u64 error = find_new(&at, directory, path, 1);
  return error ? error : done(mkdirat(at.folder, at.path, (mode_t)mode));
}
u64 sys_mkdir(u64 path, u64 mode) { return sys_mkdirat(-100, path, mode); }
// A link to a symbolic link is one to the link itself, unless a flag says otherwise.
u64 sys_linkat(u64 from_folder, u64 from, u64 to_folder, u64 to, u64 flags) {
  PLACE(old);
  PLACE(new);
  struct stat mine;
  if (find(&old, from_folder, from) < 0 || status_at(&old, &mine, flags & 0x400 ? 0 : AT_SYMLINK_NOFOLLOW) < 0) return failed();
  u64 error = find_new(&new, to_folder, to, 0);
  return error ? error : done(linkat(old.folder, old.path, new.folder, new.path, at_flags(flags)));
}
u64 sys_link(u64 from, u64 to) { return sys_linkat(-100, from, -100, to, 0); }
u64 sys_symlinkat(u64 target, u64 directory, u64 path) {
  PLACE(at);
  if (is_empty(target)) return fail(L_ENOENT);
  u64 error = find_new(&at, directory, path, 0);
  return error ? error : done(symlinkat((char *)target, at.folder, at.path));
}
u64 sys_symlink(u64 target, u64 path) { return sys_symlinkat(target, -100, path); }
u64 sys_fchmod(u64 file, u64 mode) { return done(fchmod((int)file, (mode_t)mode)); }
u64 sys_fchmodat2(u64 directory, u64 path, u64 mode, u64 flags) {
  PLACE(at);
  return find(&at, directory, path) < 0 ? failed() : done(fchmodat(at.folder, at.path, (mode_t)mode, at_flags(flags)));
}
u64 sys_fchmodat(u64 directory, u64 path, u64 mode) { return sys_fchmodat2(directory, path, mode, 0); }
u64 sys_chmod(u64 path, u64 mode) { return sys_fchmodat2(-100, path, mode, 0); }
u64 sys_fchown(u64 file, u64 user, u64 group) { return done(fchown((int)file, (uid_t)user, (gid_t)group)); }
u64 sys_fchownat(u64 directory, u64 path, u64 user, u64 group, u64 flags) {
  PLACE(at);
  return find(&at, directory, path) < 0 ? failed() : done(fchownat(at.folder, at.path, (uid_t)user, (gid_t)group, at_flags(flags)));
}
u64 sys_chown(u64 path, u64 user, u64 group) { return sys_fchownat(-100, path, user, group, 0); }
u64 sys_lchown(u64 path, u64 user, u64 group) { return sys_fchownat(-100, path, user, group, NO_FOLLOW); }
u64 sys_chdir(u64 path) {
  PLACE(at);
  if (find(&at, -100, path) < 0) return failed();
  if (at.opened < 0) return done(chdir(at.path));
  int next = openat(at.folder, at.path, O_SEARCH | O_DIRECTORY | O_CLOEXEC);
  if (next < 0) return failed();
  u64 result = done(fchdir(next));
  close(next);
  return result;
}
u64 sys_fchdir(u64 file) { return done(fchdir((int)file)); }
u64 sys_umask(u64 mask) { return umask((mode_t)mask); }

u64 sys_utimensat(u64 directory, u64 path, u64 times, u64 flags) {
  struct timespec both[2], *mine = 0;
  if (times) {
    memcpy(both, (void *)times, sizeof both);
    for (int k = 0; k < 2; k++)
      if (both[k].tv_nsec == 0x3fffffff) both[k].tv_nsec = UTIME_NOW;
      else if (both[k].tv_nsec == 0x3ffffffe) both[k].tv_nsec = UTIME_OMIT;
    mine = both;
  }
  if (!path || (!*(char *)path && flags & EMPTY_PATH)) return done(futimens((int)directory, mine));
  PLACE(at);
  return find(&at, directory, path) < 0 ? failed() : done(utimensat(at.folder, at.path, mine, at_flags(flags)));
}

// ---- Sockets

static int family(int linux_family) { return linux_family == 10 ? AF_INET6 : linux_family; }

// Linux's address begins with a family of two bytes, and macOS's with a length and a family of one.
static int address_in(u64 from, u64 size, struct sockaddr_storage *to) {
  size = (u32)size;
  if (size < 2 || size > sizeof *to) { errno = EINVAL; return -1; }
  memcpy(to, (void *)from, size);
  to->ss_family = family(*(u16 *)from);
  to->ss_len = size;
  return 0;
}
static void address_out(const struct sockaddr_storage *from, u32 length, u64 to, u64 size_at) {
  u32 room = *(u32 *)size_at;
  *(u32 *)size_at = length;
  if (length < 2) return;
  if (from->ss_family == AF_UNIX) {
    // Linux's length counts a path and its end, and a socket with no name has only a family.
    u64 path = length > 2 ? strnlen(((struct sockaddr_un *)from)->sun_path, length - 2) : 0;
    *(u32 *)size_at = length = path ? 3 + path : 2;
  }
  struct sockaddr_storage it = *from;
  u16 linux_family = from->ss_family == AF_INET6 ? 10 : from->ss_family;
  memcpy(&it, &linux_family, 2);
  memcpy((void *)to, &it, length < room ? length : room);
}

static int message_flags(u64 flags) {
  static const int pairs[][2] = {{1, MSG_OOB}, {2, MSG_PEEK}, {4, MSG_DONTROUTE}, {0x40, MSG_DONTWAIT},
                                 {0x80, MSG_EOR}, {0x100, MSG_WAITALL}, {0x4000, MSG_NOSIGNAL}};
  int mine = 0;
  for (u64 k = 0; k < sizeof pairs / sizeof *pairs; k++)
    if (flags & pairs[k][0]) { mine |= pairs[k][1]; flags &= ~(u64)pairs[k][0]; }
  // MSG_CMSG_CLOEXEC changes nothing, since no control data arrives.
  return (u32)flags & ~0x40000000u ? -1 : mine;
}

static int takes_messages(u64 socket) {
  int kind = 0;
  u32 size = sizeof kind;
  return !getsockopt((int)socket, SOL_SOCKET, SO_TYPE, &kind, &size) && kind != SOCK_STREAM;
}

u64 sys_socket(u64 domain, u64 kind, u64 protocol) {
  return set_up(socket(family((int)domain), (int)kind & 15, (int)protocol), kind);
}
u64 sys_socketpair(u64 domain, u64 kind, u64 protocol, u64 ends) {
  int *both = (int *)ends;
  if (socketpair(family((int)domain), (int)kind & 15, (int)protocol, both) < 0) return failed();
  set_up(both[0], kind);
  set_up(both[1], kind);
  return 0;
}
u64 sys_bind(u64 socket, u64 address, u64 size) {
  struct sockaddr_storage it;
  if (address_in(address, size, &it) || bind((int)socket, (void *)&it, (u32)size) < 0) return failed();
  // Linux sends to a group from the interface with this address, and macOS from that of the default route.
  struct in_addr own = ((struct sockaddr_in *)&it)->sin_addr;
  if (it.ss_family == AF_INET && own.s_addr != INADDR_ANY && takes_messages(socket))
    setsockopt((int)socket, IPPROTO_IP, IP_MULTICAST_IF, &own, sizeof own);
  return 0;
}
u64 sys_connect(u64 socket, u64 address, u64 size) {
  struct sockaddr_storage it;
  return address_in(address, size, &it) ? failed() : done(connect((int)socket, (void *)&it, (u32)size));
}
u64 sys_listen(u64 socket, u64 backlog) { return done(listen((int)socket, (int)backlog)); }
u64 sys_shutdown(u64 socket, u64 how) { return done(shutdown((int)socket, (int)how)); }
u64 sys_accept4(u64 socket, u64 address, u64 size_at, u64 flags) {
  struct sockaddr_storage it;
  u32 length = sizeof it;
  int file = accept((int)socket, (void *)&it, &length);
  if (file < 0) return failed();
  // A socket inherits this from its listener, but not on Linux.
  fcntl(file, F_SETFL, fcntl(file, F_GETFL) & ~O_NONBLOCK);
  if (address) address_out(&it, length, address, size_at);
  return set_up(file, flags);
}
u64 sys_accept4_no_address(u64 socket, u64 zero, u64 also_zero, u64 flags) { return sys_accept4(socket, 0, 0, flags); }
u64 sys_accept(u64 socket, u64 address, u64 size_at) { return sys_accept4(socket, address, size_at, 0); }
u64 sys_recvfrom(u64 socket, u64 at, u64 size, u64 flags, u64 address, u64 size_at) {
  struct sockaddr_storage it;
  u32 length = sizeof it;
  int mine = message_flags(flags);
  if (mine < 0) return fail(L_EOPNOTSUPP);
  // With no room, macOS returns at once and Linux takes a message.
  u8 rest;
  u8 is_empty = !size && takes_messages(socket);
  i64 count = recvfrom((int)socket, is_empty ? &rest : (void *)at, is_empty ? 1 : at_most(size), mine, (void *)&it, &length);
  if (count > 0 && is_empty) count = 0;
  if (count >= 0 && address) address_out(&it, length, address, size_at);
  return done(count);
}
u64 sys_recvfrom_no_address(u64 socket, u64 at, u64 size, u64 flags) { return sys_recvfrom(socket, at, size, flags, 0, 0); }
u64 sys_sendto(u64 socket, u64 at, u64 size, u64 flags, u64 address, u64 address_size) {
  struct sockaddr_storage it;
  int mine = message_flags(flags);
  if (mine < 0) return fail(L_EOPNOTSUPP);
  if (address && (u32)address_size && address_in(address, address_size, &it)) return failed();
  int has_address = address && (u32)address_size;
  return done(sendto((int)socket, (void *)at, at_most(size), mine, has_address ? (void *)&it : 0,
                     has_address ? (u32)address_size : 0));
}

struct linux_message { u64 name; u32 name_size, gap; u64 list, count, control, control_size; u32 flags, also_gap; };
u64 sys_recvmsg(u64 socket, u64 at, u64 flags) {
  struct linux_message *it = (void *)at;
  struct sockaddr_storage from;
  struct msghdr mine = {.msg_iov = (void *)it->list, .msg_iovlen = (int)it->count};
  if (it->name) { mine.msg_name = &from; mine.msg_namelen = sizeof from; }
  int mine_flags = message_flags(flags);
  if (mine_flags < 0) return fail(L_EOPNOTSUPP);
  // The same holds here, and macOS refuses an empty list.
  u8 rest;
  struct iovec one = {&rest, 1};
  u64 room = 0;
  for (u64 k = 0; k < it->count && !room; k++) room = mine.msg_iov[k].iov_len;
  if (!room && !takes_messages(socket)) return 0;
  if (!room) { mine.msg_iov = &one; mine.msg_iovlen = 1; }
  i64 count = recvmsg((int)socket, &mine, mine_flags);
  if (count < 0) return failed();
  if (!room && count) { count = 0; mine.msg_flags |= MSG_TRUNC; }
  if (it->name) address_out(&from, mine.msg_namelen, it->name, (u64)&it->name_size);
  it->control_size = 0;
  it->flags = (mine.msg_flags & MSG_TRUNC ? 0x20 : 0) | (mine.msg_flags & MSG_EOR ? 0x80 : 0) |
              (mine.msg_flags & MSG_CTRUNC ? 8 : 0) | (mine.msg_flags & MSG_OOB ? 1 : 0);
  return count;
}
u64 sys_sendmsg(u64 socket, u64 at, u64 flags) {
  struct linux_message *it = (void *)at;
  struct sockaddr_storage to;
  struct msghdr mine = {.msg_iov = (void *)it->list, .msg_iovlen = (int)it->count};
  struct iovec nothing = {&to, 0};
  if (!it->count) { mine.msg_iov = &nothing; mine.msg_iovlen = 1; }
  int mine_flags = message_flags(flags);
  // No control data is translated, such as descriptors to pass on.
  if (mine_flags < 0 || it->control_size) return fail(L_EOPNOTSUPP);
  if (it->name && it->name_size) {
    if (address_in(it->name, it->name_size, &to)) return failed();
    mine.msg_name = &to;
    mine.msg_namelen = it->name_size;
  }
  return done(sendmsg((int)socket, &mine, mine_flags));
}
u64 sys_getsockname(u64 socket, u64 address, u64 size_at) {
  struct sockaddr_storage it;
  u32 length = sizeof it;
  if (getsockname((int)socket, (void *)&it, &length) < 0) return failed();
  address_out(&it, length, address, size_at);
  return 0;
}
u64 sys_getpeername(u64 socket, u64 address, u64 size_at) {
  struct sockaddr_storage it;
  u32 length = sizeof it;
  if (getpeername((int)socket, (void *)&it, &length) < 0) return failed();
  address_out(&it, length, address, size_at);
  return 0;
}

static int option(u64 level, u64 name, int *mine) {
  static const int options[][4] = {
      {1, 2, SOL_SOCKET, SO_REUSEADDR}, {1, 3, SOL_SOCKET, SO_TYPE}, {1, 4, SOL_SOCKET, SO_ERROR},
      {1, 6, SOL_SOCKET, SO_BROADCAST}, {1, 7, SOL_SOCKET, SO_SNDBUF}, {1, 8, SOL_SOCKET, SO_RCVBUF},
      {1, 9, SOL_SOCKET, SO_KEEPALIVE}, {1, 13, SOL_SOCKET, SO_LINGER_SEC}, {1, 15, SOL_SOCKET, SO_REUSEPORT},
      {1, 20, SOL_SOCKET, SO_RCVTIMEO}, {1, 21, SOL_SOCKET, SO_SNDTIMEO}, {6, 1, IPPROTO_TCP, TCP_NODELAY},
      {6, 4, IPPROTO_TCP, TCP_KEEPALIVE}, {6, 5, IPPROTO_TCP, TCP_KEEPINTVL}, {6, 6, IPPROTO_TCP, TCP_KEEPCNT},
      {0, 2, IPPROTO_IP, IP_TTL}, {0, 33, IPPROTO_IP, IP_MULTICAST_TTL}, {0, 34, IPPROTO_IP, IP_MULTICAST_LOOP},
      {0, 35, IPPROTO_IP, IP_ADD_MEMBERSHIP}, {0, 36, IPPROTO_IP, IP_DROP_MEMBERSHIP},
      {41, 16, IPPROTO_IPV6, IPV6_UNICAST_HOPS}, {41, 18, IPPROTO_IPV6, IPV6_MULTICAST_HOPS},
      {41, 19, IPPROTO_IPV6, IPV6_MULTICAST_LOOP}, {41, 20, IPPROTO_IPV6, IPV6_JOIN_GROUP},
      {41, 21, IPPROTO_IPV6, IPV6_LEAVE_GROUP}, {41, 26, IPPROTO_IPV6, IPV6_V6ONLY},
  };
  for (u64 k = 0; k < sizeof options / sizeof *options; k++)
    if (options[k][0] == (int)level && options[k][1] == (int)name) {
      mine[0] = options[k][2];
      mine[1] = options[k][3];
      return 0;
    }
  return -1;
}
static u64 set_option(u64 socket, u64 level, u64 name, u64 value, u64 size) {
  int mine[2];
  if (option(level, name, mine)) return fail(92);
  if (mine[0] == SOL_SOCKET && (mine[1] == SO_SNDBUF || mine[1] == SO_RCVBUF) && (u32)size >= 4) {
    // Linux doubles these, between a least size and its usual limit. macOS would take 0, and then send nothing.
    i64 wanted = *(u32 *)value, least = mine[1] == SO_SNDBUF ? 4608 : 2304, most = 212992;
    int bytes = (int)((wanted < most ? wanted : most) * 2);
    if (bytes < least) bytes = (int)least;
    return done(setsockopt((int)socket, mine[0], mine[1], &bytes, sizeof bytes));
  }
  return done(setsockopt((int)socket, mine[0], mine[1], (void *)value, (u32)size));
}
static u64 get_option(u64 socket, u64 level, u64 name, u64 value, u64 size_at) {
  int mine[2];
  if (option(level, name, mine)) return fail(92);
  if (getsockopt((int)socket, mine[0], mine[1], (void *)value, (u32 *)size_at) < 0) return failed();
  int *number = (int *)value;
  if (mine[0] == SOL_SOCKET && mine[1] == SO_ERROR && *number) *number = (int)to_linux_error(*number);
  // macOS gives an option's own bit, where Linux gives 1.
  if (mine[0] == SOL_SOCKET && (mine[1] & (SO_REUSEADDR | SO_KEEPALIVE | SO_BROADCAST | SO_REUSEPORT)) && mine[1] < 0x1000)
    *number = *number != 0;
  if (mine[0] == IPPROTO_TCP && mine[1] == TCP_NODELAY) *number = *number != 0;
  // macOS gives -1 for the usual number of hops.
  if (mine[0] == IPPROTO_IPV6 && mine[1] == IPV6_UNICAST_HOPS && *number == -1) *number = 64;
  return 0;
}
#define SET(NAME) u64 sys_setsockopt_##NAME(u64 a, u64 b, u64 c, u64 d, u64 e) { return set_option(a, b, c, d, e); }
#define GET(NAME) u64 sys_getsockopt_##NAME(u64 a, u64 b, u64 c, u64 d, u64 e) { return get_option(a, b, c, d, e); }
#define BOTH(NAME) SET(NAME) GET(NAME)
BOTH(reuseaddr) BOTH(broadcast) BOTH(keepalive) BOTH(rcvtimeo) BOTH(sndtimeo) BOTH(nodelay) BOTH(sndbuf) BOTH(rcvbuf)
BOTH(reuseport) BOTH(keepidle) BOTH(keepintvl) BOTH(keepcnt) BOTH(linger) BOTH(ip_ttl) BOTH(ip_multicast_ttl)
BOTH(ip_multicast_loop) BOTH(ipv6_unicast_hops) BOTH(ipv6_multicast_hops) BOTH(ipv6_multicast_loop)
BOTH(ipv6_v6only) GET(type) GET(error) SET(ip_add_membership) SET(ip_drop_membership) SET(ipv6_add_membership)
SET(ipv6_drop_membership)

// ---- Waiting. The low bits of `poll` and the layouts of a set and a time are the same.

u64 sys_poll(u64 list, u64 count, u64 milliseconds) { return done(poll((void *)list, (u32)count, (int)milliseconds)); }
u64 sys_ppoll(u64 list, u64 count, u64 time) {
  int milliseconds = -1;
  if (time) {
    struct timespec *it = (void *)time;
    i64 whole = it->tv_sec > 2000000 ? 2000000000 : it->tv_sec * 1000 + (it->tv_nsec + 999999) / 1000000;
    milliseconds = (int)whole;
  }
  return sys_poll(list, count, milliseconds);
}

// ---- Time

static int clock_of(u64 id) {
  // Linux's CLOCK_MONOTONIC stops while the machine sleeps, and CLOCK_BOOTTIME doesn't.
  static const int clocks[] = {CLOCK_REALTIME, CLOCK_UPTIME_RAW, CLOCK_PROCESS_CPUTIME_ID, CLOCK_THREAD_CPUTIME_ID,
                               CLOCK_UPTIME_RAW, CLOCK_REALTIME, CLOCK_UPTIME_RAW, CLOCK_MONOTONIC};
  return (u32)id < 8 ? clocks[id] : -1;
}
u64 sys_clock_gettime(u64 id, u64 at) { return done(clock_gettime(clock_of(id), (void *)at)); }
u64 sys_clock_getres(u64 id, u64 at) { return done(clock_getres(clock_of(id), (void *)at)); }
u64 sys_gettimeofday(u64 at, u64 zone) {
  struct timeval mine;
  gettimeofday(&mine, 0);
  ((i64 *)at)[0] = mine.tv_sec;
  ((i64 *)at)[1] = mine.tv_usec;
  if (zone) *(u64 *)zone = 0;
  return 0;
}
u64 sys_time(u64 at) {
  i64 now = time(0);
  if (at) *(i64 *)at = now;
  return now;
}
u64 sys_nanosleep(u64 time, u64 rest) {
  if (!time) return fail(L_EFAULT);
  return done(nanosleep((void *)time, (void *)rest));
}
u64 sys_clock_nanosleep(u64 id, u64 flags, u64 time, u64 rest) {
  if (!time) return fail(L_EFAULT);
  if (!(flags & 1)) return sys_nanosleep(time, rest);
  struct timespec it = *(struct timespec *)time, now;
  if (clock_gettime(clock_of(id), &now) < 0) return failed();
  i64 left = (it.tv_sec - now.tv_sec) * 1000000000 + it.tv_nsec - now.tv_nsec;
  if (left <= 0) return 0;
  it = (struct timespec){left / 1000000000, left % 1000000000};
  return done(nanosleep(&it, 0));
}

// ---- The process and the machine

_Noreturn u64 sys_exit_group(u64 status) { rt_exit((u8)status); }
u64 sys_getpid(void) { return getpid(); }
u64 sys_getppid(void) { return getppid(); }
u64 sys_getpgrp(void) { return getpgrp(); }
u64 sys_getpgid(u64 id) { return done(getpgid((int)id)); }
u64 sys_getsid(u64 id) { return done(getsid((int)id)); }
u64 sys_setsid(void) { return done(setsid()); }
// A thread's name has at most 15 bytes and a zero.
u64 sys_prctl_set_name(u64 option, u64 name) {
  char text[16] = {0};
  strncpy(text, (char *)name, 15);
  int error = pthread_setname_np(text);
  return error ? fail(to_linux_error(error)) : 0;
}
u64 sys_prctl_get_name(u64 option, u64 name) {
  char text[64] = {0};
  pthread_getname_np(pthread_self(), text, sizeof text);
  memset((void *)name, 0, 16);
  strncpy((char *)name, text, 15);
  return 0;
}
u64 sys_gettid(void) {
  u64 id;
  // The first thread has the process's id.
  if (rt_is_first) return getpid();
  pthread_threadid_np(0, &id);
  return id & 0x7fffffff;
}
u64 sys_getuid(void) { return getuid(); }
u64 sys_geteuid(void) { return geteuid(); }
u64 sys_getgid(void) { return getgid(); }
u64 sys_getegid(void) { return getegid(); }
u64 sys_getgroups(u64 count, u64 at) { return done(getgroups((int)count, (void *)at)); }

u64 sys_getrandom(u64 at, u64 size, u64 flags) {
  if (size > 0x1ffffff) size = 0x1ffffff;
  arc4random_buf((void *)at, size);
  return size;
}

// It has one bit for each processor. No thread of macOS can be held to some of them.
u64 sys_sched_getaffinity(u64 process, u64 size, u64 at) {
  int count = 1;
  size_t room = sizeof count;
  sysctlbyname("hw.logicalcpu", &count, &room, 0, 0);
  u64 bytes = (count + 63) / 64 * 8;
  if ((u32)size < bytes) return fail(L_EINVAL);
  memset((void *)at, 0, bytes);
  for (int k = 0; k < count; k++) ((ptr)at)[k / 8] |= 1 << k % 8;
  return bytes;
}

u64 sys_uname(u64 at) {
  struct utsname mine;
  if (uname(&mine) < 0) return failed();
  const char *fields[] = {mine.sysname, mine.nodename, mine.release, mine.version, mine.machine, "(none)"};
  for (int k = 0; k < 6; k++) strlcpy((char *)at + 65 * k, fields[k], 65);
  return 0;
}

u64 sys_getrusage(u64 whose, u64 at) {
  struct rusage mine;
  if (getrusage((int)whose, &mine) < 0) return failed();
  i64 it[18] = {mine.ru_utime.tv_sec, mine.ru_utime.tv_usec, mine.ru_stime.tv_sec, mine.ru_stime.tv_usec,
                // In KiB, where macOS counts bytes.
                mine.ru_maxrss / 1024, mine.ru_ixrss, mine.ru_idrss, mine.ru_isrss, mine.ru_minflt, mine.ru_majflt,
                mine.ru_nswap, mine.ru_inblock, mine.ru_oublock, mine.ru_msgsnd, mine.ru_msgrcv, mine.ru_nsignals,
                mine.ru_nvcsw, mine.ru_nivcsw};
  memcpy((void *)at, it, sizeof it);
  return 0;
}

// ---- Signals, for `std::signal`: a thread that waits for them writes each to a pipe, in place of a signalfd.

static const u8 mac_signals[32] = {
    0, SIGHUP, SIGINT, SIGQUIT, SIGILL, SIGTRAP, SIGABRT, SIGBUS, SIGFPE, SIGKILL, SIGUSR1, SIGSEGV, SIGUSR2, SIGPIPE,
    SIGALRM, SIGTERM, 0, SIGCHLD, SIGCONT, SIGSTOP, SIGTSTP, SIGTTIN, SIGTTOU, SIGURG, SIGXCPU, SIGXFSZ, SIGVTALRM,
    SIGPROF, SIGWINCH, SIGIO, 0, SIGSYS};

static sigset_t signals_in(u64 at) {
  u64 bits = *(u64 *)at;
  sigset_t mine;
  sigemptyset(&mine);
  for (int k = 1; k < 32; k++)
    if (bits >> (k - 1) & 1 && mac_signals[k]) sigaddset(&mine, mac_signals[k]);
  return mine;
}
u64 sys_rt_sigprocmask_block(u64 how, u64 set) {
  sigset_t mine = signals_in(set);
  int error = pthread_sigmask(SIG_BLOCK, &mine, 0);
  return error ? fail(to_linux_error(error)) : 0;
}

struct watch { sigset_t set; int to; };
static void *watch_signals(void *it) {
  struct watch watch = *(struct watch *)it;
  free(it);
  for (int signal; !sigwait(&watch.set, &signal);) {
    // Linux's signalfd_siginfo has the signal's number first.
    u32 record[32] = {0};
    while (record[0] < 31 && mac_signals[record[0]] != signal) record[0]++;
    if (write(watch.to, record, sizeof record) < 0 && errno == EBADF) break;
  }
  return 0;
}
u64 sys_signalfd4(u64 file, u64 set, u64 size, u64 flags) {
  int ends[2];
  pthread_t thread;
  // It can't change the signals of a descriptor that it made before.
  if ((int)file != -1) return fail(L_EOPNOTSUPP);
  if (pipe(ends) < 0) return failed();
  struct watch *it = malloc(sizeof *it);
  if (!it) {
    close(ends[0]);
    close(ends[1]);
    return fail(L_ENOMEM);
  }
  set_up(ends[0], flags);
  set_up(ends[1], 02000000);
  *it = (struct watch){signals_in(set), ends[1]};
  // That thread has to start with all signals blocked, or one that comes before it runs would kill the process.
  sigset_t all, mask;
  sigfillset(&all);
  pthread_sigmask(SIG_SETMASK, &all, &mask);
  int error = pthread_create(&thread, 0, watch_signals, it);
  pthread_sigmask(SIG_SETMASK, &mask, 0);
  if (error) {
    free(it);
    close(ends[0]);
    close(ends[1]);
    return fail(to_linux_error(error));
  }
  pthread_detach(thread);
  return ends[0];
}
