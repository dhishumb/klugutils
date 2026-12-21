/*
 * earwig in-process traffic interposer (macOS).
 *
 * Loaded with DYLD_INSERT_LIBRARIES into programs earwig starts. It
 * interposes the socket calls a program makes through libSystem (accept,
 * connect, close, dup2, read/write and their vector, recv/send, msg and
 * $NOCANCEL forms, sendfile) and sends a copy of the bytes on TCP
 * connections, with the connection's addresses and direction, to earwig
 * over a unix datagram socket whose path is in EARWIG_IP_SOCK. earwig
 * decodes them as if it had captured the packets.
 *
 * Rules this file keeps, because it runs inside someone else's program:
 *  - never change what a call returns, or errno;
 *  - never block: every send is MSG_DONTWAIT on a non-blocking socket; a
 *    full buffer drops the message and counts it;
 *  - never allocate: headers live on the stack, payloads are sent from
 *    the caller's own buffers (sendmsg with iovecs);
 *  - re-entrancy: a per-thread flag (pthread TSD, no allocation) turns the
 *    hooks into plain pass-through inside our own work and inside a
 *    hooked call that calls another hooked call (recv -> recvfrom);
 *  - inert when EARWIG_IP_SOCK is unset or earwig is gone (first refused
 *    send stops everything);
 *  - fork: the child sends its own hello; exec: our socket is close-on-
 *    exec and the next image loads us again (the variables are inherited).
 *
 * Wire format (little-endian; see earwig_core::inproc::proto):
 *   header (40 bytes) + payload
 *   HELLO payload: u32 ppid, u32 flags, u32 protocol, then the executable path
 *   OPEN  payload: u8 role, then two addresses (u8 family 4|6, u8 pad,
 *                  u16 port, 16 bytes ip), local first
 *   DATA  payload: the bytes (flag SKIPPED: none; `len` says how many)
 *   CLOSE payload: u64 bytes read, u64 bytes written
 *   DROPS payload: u64 messages, u64 bytes dropped so far
 *   THREAD payload: u64 thread id (pthread_threadid_np) that writes on the
 *                  connection from now on; sent before a write whenever
 *                  the writing thread differs from the last one sent for
 *                  that connection (so once for most connections)
 */

#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <mach-o/dyld.h>

#define EW_MAGIC 0x31495745u /* "EWI1" */
#define EW_PROTOCOL 1u

enum { K_HELLO = 1, K_OPEN = 2, K_DATA = 3, K_CLOSE = 4, K_DROPS = 5, K_THREAD = 6 };
enum { ROLE_ACCEPT = 1, ROLE_CONNECT = 2, ROLE_FOUND = 3 };
enum { DIR_IN = 0, DIR_OUT = 1 };
enum { FL_SKIPPED = 1 };

/* fd states */
enum { ST_UNKNOWN = 0, ST_SKIP = 1, ST_TCP = 2 };
/* what to send of a TCP connection, decided by its first bytes */
enum { MODE_UNDECIDED = 0, MODE_ALL = 1, MODE_FIRST = 2 };

#define EW_MAXFD 16384
/* Largest datagram payload (the socket's send buffer is raised to fit). */
#define EW_CHUNK (60 * 1024)
/* Of a connection that is not HTTP (TLS, databases), only the first
 * message each way is sent (a TLS ClientHello names the server). */
#define EW_FIRST_MAX (16 * 1024)
#define EW_MAXIOV 16

struct ew_hdr {
    uint32_t magic;
    uint8_t version;
    uint8_t kind;
    uint8_t dir;
    uint8_t flags;
    uint32_t pid;
    uint32_t conn;
    int32_t fd;
    uint32_t len;
    uint64_t offset;
    uint64_t ts_us;
};

struct ew_addr {
    uint8_t family; /* 4 or 6, 0 unknown */
    uint8_t pad;
    uint16_t port;
    uint8_t ip[16];
};

struct ew_fd {
    _Atomic uint8_t state;
    _Atomic uint8_t mode;
    _Atomic uint32_t conn;
    _Atomic uint64_t off[2];
    /* The thread last reported writing on it (K_THREAD), 0 for none. */
    _Atomic uint64_t writer;
};

static struct ew_fd g_fds[EW_MAXFD];
static _Atomic int g_sock = -1;
static _Atomic int g_ready = 0;
static _Atomic int g_dead = 1;
static _Atomic uint32_t g_conn_seq = 0;
static _Atomic uint32_t g_pid = 0;
static _Atomic uint64_t g_drops = 0;
static _Atomic uint64_t g_drop_bytes = 0;
static _Atomic uint64_t g_drops_sent = 0;
static pthread_key_t g_busy_key;
static struct sockaddr_un g_addr;

/* ---- the real calls ---------------------------------------------------
 * Inside the interposing image, calls bind to the originals. The
 * $NOCANCEL forms are reached through their exported names. */

#define NC(name) __asm("_" #name "$NOCANCEL")
extern ssize_t read_nc(int, void *, size_t) NC(read);
extern ssize_t write_nc(int, const void *, size_t) NC(write);
extern ssize_t readv_nc(int, const struct iovec *, int) NC(readv);
extern ssize_t writev_nc(int, const struct iovec *, int) NC(writev);
extern ssize_t recv_nc(int, void *, size_t, int) NC(recv);
extern ssize_t send_nc(int, const void *, size_t, int) NC(send);
extern ssize_t recvfrom_nc(int, void *, size_t, int, struct sockaddr *, socklen_t *) NC(recvfrom);
extern ssize_t sendto_nc(int, const void *, size_t, int, const struct sockaddr *, socklen_t) NC(sendto);
extern ssize_t recvmsg_nc(int, struct msghdr *, int) NC(recvmsg);
extern ssize_t sendmsg_nc(int, const struct msghdr *, int) NC(sendmsg);
extern int accept_nc(int, struct sockaddr *, socklen_t *) NC(accept);
extern int connect_nc(int, const struct sockaddr *, socklen_t) NC(connect);
extern int close_nc(int) NC(close);

/* ---- re-entrancy ------------------------------------------------------ */

static inline int ew_enter(void) {
    if (!atomic_load_explicit(&g_ready, memory_order_acquire)) return 0;
    if (pthread_getspecific(g_busy_key) != NULL) return 0;
    pthread_setspecific(g_busy_key, (void *)1);
    return 1;
}

static inline void ew_leave(int entered) {
    if (entered) pthread_setspecific(g_busy_key, NULL);
}

static inline int ew_on(void) {
    return !atomic_load_explicit(&g_dead, memory_order_relaxed);
}

static uint64_t ew_now_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (uint64_t)ts.tv_sec * 1000000u + (uint64_t)ts.tv_nsec / 1000u;
}

static void ew_hdr_init(struct ew_hdr *h, uint8_t kind, int fd, uint32_t conn) {
    memset(h, 0, sizeof *h);
    h->magic = EW_MAGIC;
    h->version = EW_PROTOCOL;
    h->kind = kind;
    h->pid = atomic_load_explicit(&g_pid, memory_order_relaxed);
    h->fd = fd;
    h->conn = conn;
    h->ts_us = ew_now_us();
}

/* ---- the channel to earwig -------------------------------------------- */

static int ew_open_socket(void) {
    int s = socket(AF_UNIX, SOCK_DGRAM, 0);
    if (s < 0) return -1;
    int size = 256 * 1024;
    setsockopt(s, SOL_SOCKET, SO_SNDBUF, &size, sizeof size);
    int one = 1;
    setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
    /* Out of the way of the program's own low descriptors. */
    struct rlimit rl;
    int floor = 0;
    if (getrlimit(RLIMIT_NOFILE, &rl) == 0 && rl.rlim_cur != RLIM_INFINITY && rl.rlim_cur > 128) {
        floor = (int)(rl.rlim_cur > 1024 ? 1000 : rl.rlim_cur - 32);
    }
    if (floor > 0) {
        int high = fcntl(s, F_DUPFD_CLOEXEC, floor);
        if (high >= 0) {
            close_nc(s);
            s = high;
        }
    }
    fcntl(s, F_SETFD, FD_CLOEXEC);
    int fl = fcntl(s, F_GETFL);
    if (fl >= 0) fcntl(s, F_SETFL, fl | O_NONBLOCK);
    if (connect_nc(s, (struct sockaddr *)&g_addr, sizeof g_addr) != 0) {
        close_nc(s);
        return -1;
    }
    return s;
}

static void ew_gone(void) {
    atomic_store(&g_dead, 1);
}

/* Send one message; payload from iovecs. Never blocks. */
static void ew_sendv(struct ew_hdr *h, const struct iovec *payload, int n) {
    int s = atomic_load_explicit(&g_sock, memory_order_relaxed);
    if (s < 0) {
        /* The program closed our descriptor (a close-everything loop):
         * open a new one. */
        s = ew_open_socket();
        if (s < 0) {
            ew_gone();
            return;
        }
        int expected = -1;
        if (!atomic_compare_exchange_strong(&g_sock, &expected, s)) {
            close_nc(s);
            s = expected;
        }
    }
    struct iovec iov[EW_MAXIOV + 1];
    iov[0].iov_base = h;
    iov[0].iov_len = sizeof *h;
    int cnt = 1;
    for (int i = 0; i < n && cnt <= EW_MAXIOV; i++) iov[cnt++] = payload[i];
    struct msghdr m;
    memset(&m, 0, sizeof m);
    m.msg_iov = iov;
    m.msg_iovlen = cnt;
    ssize_t r = sendmsg_nc(s, &m, MSG_DONTWAIT);
    if (r >= 0) return;
    switch (errno) {
    case EAGAIN:
    case ENOBUFS:
    case EINTR:
    case EMSGSIZE:
        atomic_fetch_add(&g_drops, 1);
        atomic_fetch_add(&g_drop_bytes, h->len);
        break;
    case EBADF:
    case ENOTSOCK:
        /* Not ours any more (closed behind our back and reused): forget
         * it without touching it. */
        atomic_compare_exchange_strong(&g_sock, &s, -1);
        break;
    default:
        /* ECONNREFUSED, ENOENT, EPIPE, ENOTCONN: earwig is gone. */
        ew_gone();
        break;
    }
}

static void ew_send_bytes(struct ew_hdr *h, const void *p, size_t n) {
    struct iovec v = {(void *)p, n};
    ew_sendv(h, &v, n ? 1 : 0);
}

static void ew_report_drops(void) {
    uint64_t d = atomic_load_explicit(&g_drops, memory_order_relaxed);
    if (d == atomic_load_explicit(&g_drops_sent, memory_order_relaxed)) return;
    atomic_store(&g_drops_sent, d);
    uint64_t p[2] = {d, atomic_load(&g_drop_bytes)};
    struct ew_hdr h;
    ew_hdr_init(&h, K_DROPS, -1, 0);
    h.len = sizeof p;
    ew_send_bytes(&h, p, sizeof p);
}

static void ew_hello(void) {
    char path[1024];
    uint32_t size = sizeof path;
    size_t plen = 0;
    if (_NSGetExecutablePath(path, &size) == 0) plen = strnlen(path, sizeof path);
    uint32_t head[3] = {(uint32_t)getppid(), 0, EW_PROTOCOL};
    struct iovec v[2] = {{head, sizeof head}, {path, plen}};
    struct ew_hdr h;
    ew_hdr_init(&h, K_HELLO, -1, 0);
    h.len = (uint32_t)(sizeof head + plen);
    ew_sendv(&h, v, 2);
}

/* ---- connection table -------------------------------------------------- */

static int ew_addr_of(const struct sockaddr *sa, struct ew_addr *out) {
    memset(out, 0, sizeof *out);
    if (sa->sa_family == AF_INET) {
        const struct sockaddr_in *a = (const struct sockaddr_in *)sa;
        out->family = 4;
        out->port = ntohs(a->sin_port);
        memcpy(out->ip, &a->sin_addr, 4);
        return 1;
    }
    if (sa->sa_family == AF_INET6) {
        const struct sockaddr_in6 *a = (const struct sockaddr_in6 *)sa;
        out->family = 6;
        out->port = ntohs(a->sin6_port);
        memcpy(out->ip, &a->sin6_addr, 16);
        return 1;
    }
    return 0;
}

static void ew_reset(int fd) {
    if (fd < 0 || fd >= EW_MAXFD) return;
    struct ew_fd *e = &g_fds[fd];
    atomic_store(&e->state, ST_UNKNOWN);
    atomic_store(&e->mode, MODE_UNDECIDED);
    atomic_store(&e->conn, 0);
    atomic_store(&e->off[0], 0);
    atomic_store(&e->off[1], 0);
    atomic_store(&e->writer, 0);
}

/* The connection on `fd` ended (close, or dup2 over it). */
static void ew_closed(int fd) {
    if (fd < 0 || fd >= EW_MAXFD) return;
    struct ew_fd *e = &g_fds[fd];
    if (atomic_load(&e->state) == ST_TCP && ew_on()) {
        uint64_t p[2] = {atomic_load(&e->off[DIR_IN]), atomic_load(&e->off[DIR_OUT])};
        struct ew_hdr h;
        ew_hdr_init(&h, K_CLOSE, fd, atomic_load(&e->conn));
        h.len = sizeof p;
        ew_send_bytes(&h, p, sizeof p);
    }
    ew_reset(fd);
}

/* Start tracking `fd` as a TCP connection if it is one. `peer` may be
 * NULL (looked up). Returns 1 when tracked. */
static int ew_track(int fd, int role, const struct sockaddr *peer) {
    if (fd < 0 || fd >= EW_MAXFD || fd == atomic_load(&g_sock)) return 0;
    struct ew_fd *e = &g_fds[fd];
    int type = 0;
    socklen_t tl = sizeof type;
    if (getsockopt(fd, SOL_SOCKET, SO_TYPE, &type, &tl) != 0 || type != SOCK_STREAM) {
        atomic_store(&e->state, ST_SKIP);
        return 0;
    }
    struct sockaddr_storage ls, rs;
    socklen_t ll = sizeof ls, rl = sizeof rs;
    struct ew_addr addrs[2];
    if (getsockname(fd, (struct sockaddr *)&ls, &ll) != 0 || !ew_addr_of((struct sockaddr *)&ls, &addrs[0])) {
        atomic_store(&e->state, ST_SKIP);
        return 0;
    }
    if (peer == NULL) {
        if (getpeername(fd, (struct sockaddr *)&rs, &rl) != 0) {
            /* Not connected (yet): decide at the next call. */
            return 0;
        }
        peer = (struct sockaddr *)&rs;
    }
    if (!ew_addr_of(peer, &addrs[1])) {
        atomic_store(&e->state, ST_SKIP);
        return 0;
    }
    uint32_t conn = atomic_fetch_add(&g_conn_seq, 1) + 1;
    atomic_store(&e->mode, MODE_UNDECIDED);
    atomic_store(&e->off[0], 0);
    atomic_store(&e->off[1], 0);
    atomic_store(&e->writer, 0);
    atomic_store(&e->conn, conn);
    atomic_store(&e->state, ST_TCP);
    uint8_t r = (uint8_t)role;
    struct iovec v[2] = {{&r, 1}, {addrs, sizeof addrs}};
    struct ew_hdr h;
    ew_hdr_init(&h, K_OPEN, fd, conn);
    h.len = (uint32_t)(1 + sizeof addrs);
    ew_report_drops();
    ew_sendv(&h, v, 2);
    return 1;
}

/* HTTP/1.x request or response line, or the HTTP/2 preface. */
static int ew_looks_http(const uint8_t *p, size_t n) {
    static const char *const starts[] = {"GET ", "POST", "PUT ", "HEAD", "DELE", "OPTI",
                                         "PATC", "CONN", "TRAC", "PRI ", "HTTP"};
    if (n == 0) return 0;
    for (size_t i = 0; i < sizeof starts / sizeof starts[0]; i++) {
        size_t k = n < 4 ? n : 4;
        if (memcmp(p, starts[i], k) == 0) return 1;
    }
    return 0;
}

/* Bytes moved on `fd` in direction `dir`: send them (all of them for
 * HTTP, the first message for anything else). */
static void ew_io(int fd, int dir, const struct iovec *iov, int iovcnt, ssize_t r) {
    if (r <= 0 || fd < 0 || fd >= EW_MAXFD) return;
    struct ew_fd *e = &g_fds[fd];
    uint8_t st = atomic_load_explicit(&e->state, memory_order_relaxed);
    if (st == ST_SKIP) return;
    if (st == ST_UNKNOWN) {
        if (fd == atomic_load(&g_sock) || !ew_track(fd, ROLE_FOUND, NULL)) return;
    }
    uint64_t off = atomic_fetch_add(&e->off[dir], (uint64_t)r);
    uint8_t mode = atomic_load(&e->mode);
    if (mode == MODE_UNDECIDED) {
        uint8_t first[4];
        size_t got = 0;
        for (int i = 0; i < iovcnt && got < sizeof first && got < (size_t)r; i++) {
            size_t take = iov[i].iov_len;
            if (take > sizeof first - got) take = sizeof first - got;
            if (take > (size_t)r - got) take = (size_t)r - got;
            memcpy(first + got, iov[i].iov_base, take);
            got += take;
        }
        uint8_t want = ew_looks_http(first, got) ? MODE_ALL : MODE_FIRST;
        uint8_t expected = MODE_UNDECIDED;
        atomic_compare_exchange_strong(&e->mode, &expected, want);
        mode = atomic_load(&e->mode);
    }
    uint32_t conn = atomic_load(&e->conn);
    if (dir == DIR_OUT) {
        /* Which thread writes: earwig ties an outbound call to the
         * incoming call (and the step) running on that thread. */
        uint64_t tid = 0;
        if (pthread_threadid_np(NULL, &tid) == 0 && tid != 0 &&
            atomic_exchange(&e->writer, tid) != tid) {
            struct ew_hdr th;
            ew_hdr_init(&th, K_THREAD, fd, conn);
            th.dir = DIR_OUT;
            th.len = sizeof tid;
            ew_send_bytes(&th, &tid, sizeof tid);
        }
    }
    size_t total = (size_t)r;
    if (mode == MODE_FIRST) {
        if (off != 0) return; /* only the first message each way */
        if (total > EW_FIRST_MAX) total = EW_FIRST_MAX;
    }
    ew_report_drops();
    /* Walk the iovecs, cutting datagrams of at most EW_CHUNK bytes and
     * EW_MAXIOV pieces. */
    int i = 0;
    size_t in_iov = 0, done = 0;
    while (done < total && ew_on()) {
        struct iovec part[EW_MAXIOV];
        int n = 0;
        size_t len = 0;
        while (n < EW_MAXIOV && len < EW_CHUNK && done + len < total && i < iovcnt) {
            size_t avail = iov[i].iov_len - in_iov;
            size_t take = avail;
            if (take > EW_CHUNK - len) take = EW_CHUNK - len;
            if (take > total - done - len) take = total - done - len;
            if (take > 0) {
                part[n].iov_base = (char *)iov[i].iov_base + in_iov;
                part[n].iov_len = take;
                n++;
                len += take;
            }
            in_iov += take;
            if (in_iov >= iov[i].iov_len) {
                i++;
                in_iov = 0;
            }
        }
        if (len == 0) break;
        struct ew_hdr h;
        ew_hdr_init(&h, K_DATA, fd, conn);
        h.dir = (uint8_t)dir;
        h.len = (uint32_t)len;
        h.offset = off + done;
        ew_sendv(&h, part, n);
        done += len;
    }
}

static void ew_io1(int fd, int dir, const void *buf, ssize_t r) {
    if (r <= 0) return;
    struct iovec v = {(void *)buf, (size_t)r};
    ew_io(fd, dir, &v, 1, r);
}

/* Bytes sent without passing through user memory (sendfile): counted,
 * marked skipped, so the decoder knows a stretch is missing. */
static void ew_skipped(int fd, int dir, uint64_t n) {
    if (n == 0 || fd < 0 || fd >= EW_MAXFD) return;
    struct ew_fd *e = &g_fds[fd];
    if (atomic_load(&e->state) != ST_TCP) return;
    uint64_t off = atomic_fetch_add(&e->off[dir], n);
    if (atomic_load(&e->mode) != MODE_ALL) return;
    struct ew_hdr h;
    ew_hdr_init(&h, K_DATA, fd, atomic_load(&e->conn));
    h.dir = (uint8_t)dir;
    h.flags = FL_SKIPPED;
    h.len = (uint32_t)(n > 0xffffffffu ? 0xffffffffu : n);
    h.offset = off;
    ew_sendv(&h, NULL, 0);
}

/* ---- setup ---------------------------------------------------------------- */

static void ew_after_fork_child(void) {
    atomic_store(&g_pid, (uint32_t)getpid());
    atomic_store(&g_drops, 0);
    atomic_store(&g_drop_bytes, 0);
    atomic_store(&g_drops_sent, 0);
    if (ew_on()) ew_hello();
}

__attribute__((constructor)) static void ew_init(void) {
    const char *path = getenv("EARWIG_IP_SOCK");
    if (path == NULL || path[0] == '\0' || strlen(path) >= sizeof g_addr.sun_path) return;
    if (pthread_key_create(&g_busy_key, NULL) != 0) return;
    memset(&g_addr, 0, sizeof g_addr);
    g_addr.sun_family = AF_UNIX;
    g_addr.sun_len = sizeof g_addr;
    strncpy(g_addr.sun_path, path, sizeof g_addr.sun_path - 1);
    atomic_store(&g_pid, (uint32_t)getpid());
    int s = ew_open_socket();
    if (s < 0) return;
    atomic_store(&g_sock, s);
    atomic_store(&g_dead, 0);
    pthread_atfork(NULL, NULL, ew_after_fork_child);
    ew_hello();
    atomic_store_explicit(&g_ready, 1, memory_order_release);
}

/* ---- the hooks ------------------------------------------------------------- */

#define INTERPOSE(repl, orig)                                                   \
    __attribute__((used)) static const struct {                                 \
        const void *replacement;                                                \
        const void *original;                                                   \
    } ew_interpose_##repl __attribute__((section("__DATA,__interpose"))) = {    \
        (const void *)(unsigned long)&repl, (const void *)(unsigned long)&orig}

/* Run the real call with hooks off, then record if this is the
 * outermost hooked call; errno is preserved. */
#define HOOK_BODY(call, record)                                                 \
    int entered = ew_enter();                                                   \
    __typeof__(call) r = call;                                                  \
    if (entered) {                                                              \
        int saved = errno;                                                      \
        if (ew_on()) { record; }                                                \
        ew_leave(entered);                                                      \
        errno = saved;                                                          \
    }                                                                           \
    return r

static ssize_t ew_read(int fd, void *b, size_t n) { HOOK_BODY(read(fd, b, n), ew_io1(fd, DIR_IN, b, r)); }
static ssize_t ew_read_nc(int fd, void *b, size_t n) { HOOK_BODY(read_nc(fd, b, n), ew_io1(fd, DIR_IN, b, r)); }
static ssize_t ew_write(int fd, const void *b, size_t n) { HOOK_BODY(write(fd, b, n), ew_io1(fd, DIR_OUT, b, r)); }
static ssize_t ew_write_nc(int fd, const void *b, size_t n) { HOOK_BODY(write_nc(fd, b, n), ew_io1(fd, DIR_OUT, b, r)); }
static ssize_t ew_readv(int fd, const struct iovec *v, int c) { HOOK_BODY(readv(fd, v, c), ew_io(fd, DIR_IN, v, c, r)); }
static ssize_t ew_readv_nc(int fd, const struct iovec *v, int c) { HOOK_BODY(readv_nc(fd, v, c), ew_io(fd, DIR_IN, v, c, r)); }
static ssize_t ew_writev(int fd, const struct iovec *v, int c) { HOOK_BODY(writev(fd, v, c), ew_io(fd, DIR_OUT, v, c, r)); }
static ssize_t ew_writev_nc(int fd, const struct iovec *v, int c) { HOOK_BODY(writev_nc(fd, v, c), ew_io(fd, DIR_OUT, v, c, r)); }
/* MSG_PEEK leaves the bytes queued: they are recorded when really read. */
static ssize_t ew_recv(int fd, void *b, size_t n, int f) {
    HOOK_BODY(recv(fd, b, n, f), if (!(f & MSG_PEEK)) ew_io1(fd, DIR_IN, b, r));
}
static ssize_t ew_recv_nc(int fd, void *b, size_t n, int f) {
    HOOK_BODY(recv_nc(fd, b, n, f), if (!(f & MSG_PEEK)) ew_io1(fd, DIR_IN, b, r));
}
static ssize_t ew_send(int fd, const void *b, size_t n, int f) { HOOK_BODY(send(fd, b, n, f), ew_io1(fd, DIR_OUT, b, r)); }
static ssize_t ew_send_nc(int fd, const void *b, size_t n, int f) { HOOK_BODY(send_nc(fd, b, n, f), ew_io1(fd, DIR_OUT, b, r)); }
static ssize_t ew_recvfrom(int fd, void *b, size_t n, int f, struct sockaddr *a, socklen_t *l) {
    HOOK_BODY(recvfrom(fd, b, n, f, a, l), if (!(f & MSG_PEEK)) ew_io1(fd, DIR_IN, b, r));
}
static ssize_t ew_recvfrom_nc(int fd, void *b, size_t n, int f, struct sockaddr *a, socklen_t *l) {
    HOOK_BODY(recvfrom_nc(fd, b, n, f, a, l), if (!(f & MSG_PEEK)) ew_io1(fd, DIR_IN, b, r));
}
static ssize_t ew_sendto(int fd, const void *b, size_t n, int f, const struct sockaddr *a, socklen_t l) {
    HOOK_BODY(sendto(fd, b, n, f, a, l), ew_io1(fd, DIR_OUT, b, r));
}
static ssize_t ew_sendto_nc(int fd, const void *b, size_t n, int f, const struct sockaddr *a, socklen_t l) {
    HOOK_BODY(sendto_nc(fd, b, n, f, a, l), ew_io1(fd, DIR_OUT, b, r));
}
static ssize_t ew_recvmsg(int fd, struct msghdr *m, int f) {
    HOOK_BODY(recvmsg(fd, m, f), if (!(f & MSG_PEEK)) ew_io(fd, DIR_IN, m->msg_iov, m->msg_iovlen, r));
}
static ssize_t ew_recvmsg_nc(int fd, struct msghdr *m, int f) {
    HOOK_BODY(recvmsg_nc(fd, m, f), if (!(f & MSG_PEEK)) ew_io(fd, DIR_IN, m->msg_iov, m->msg_iovlen, r));
}
static ssize_t ew_sendmsg(int fd, const struct msghdr *m, int f) {
    HOOK_BODY(sendmsg(fd, m, f), ew_io(fd, DIR_OUT, m->msg_iov, m->msg_iovlen, r));
}
static ssize_t ew_sendmsg_nc(int fd, const struct msghdr *m, int f) {
    HOOK_BODY(sendmsg_nc(fd, m, f), ew_io(fd, DIR_OUT, m->msg_iov, m->msg_iovlen, r));
}

static int ew_accept_impl(int r, struct sockaddr *a, socklen_t *l) {
    if (r < 0) return r;
    ew_reset(r);
    /* The caller's address buffer may be missing or short: look it up. */
    (void)a;
    (void)l;
    ew_track(r, ROLE_ACCEPT, NULL);
    return r;
}
static int ew_accept(int s, struct sockaddr *a, socklen_t *l) { HOOK_BODY(accept(s, a, l), ew_accept_impl(r, a, l)); }
static int ew_accept_nc(int s, struct sockaddr *a, socklen_t *l) { HOOK_BODY(accept_nc(s, a, l), ew_accept_impl(r, a, l)); }

static void ew_connect_impl(int fd, int r, int err, const struct sockaddr *a) {
    if (a == NULL || (a->sa_family != AF_INET && a->sa_family != AF_INET6)) return;
    if (r != 0 && err != EINPROGRESS) return;
    if (fd >= 0 && fd < EW_MAXFD && atomic_load(&g_fds[fd].state) == ST_TCP) ew_closed(fd);
    ew_reset(fd);
    ew_track(fd, ROLE_CONNECT, a);
}
static int ew_connect(int fd, const struct sockaddr *a, socklen_t l) {
    int entered = ew_enter();
    int r = connect(fd, a, l);
    if (entered) {
        int saved = errno;
        if (ew_on()) ew_connect_impl(fd, r, r == 0 ? 0 : saved, a);
        ew_leave(entered);
        errno = saved;
    }
    return r;
}
static int ew_connect_nc(int fd, const struct sockaddr *a, socklen_t l) {
    int entered = ew_enter();
    int r = connect_nc(fd, a, l);
    if (entered) {
        int saved = errno;
        if (ew_on()) ew_connect_impl(fd, r, r == 0 ? 0 : saved, a);
        ew_leave(entered);
        errno = saved;
    }
    return r;
}

/* Closing our own descriptor: let it go and open another when needed. */
static void ew_before_close(int fd) {
    int s = atomic_load(&g_sock);
    if (fd >= 0 && fd == s) atomic_compare_exchange_strong(&g_sock, &s, -1);
}
static int ew_close(int fd) {
    int entered = ew_enter();
    if (entered) {
        ew_before_close(fd);
        if (ew_on()) ew_closed(fd);
        else ew_reset(fd);
    } else if (atomic_load_explicit(&g_ready, memory_order_acquire)) {
        ew_before_close(fd);
        ew_reset(fd);
    }
    int r = close(fd);
    if (entered) {
        int saved = errno;
        ew_leave(entered);
        errno = saved;
    }
    return r;
}
static int ew_close_nc(int fd) {
    int entered = ew_enter();
    if (entered) {
        ew_before_close(fd);
        if (ew_on()) ew_closed(fd);
        else ew_reset(fd);
    } else if (atomic_load_explicit(&g_ready, memory_order_acquire)) {
        ew_before_close(fd);
        ew_reset(fd);
    }
    int r = close_nc(fd);
    if (entered) {
        int saved = errno;
        ew_leave(entered);
        errno = saved;
    }
    return r;
}

static int ew_dup2(int from, int to) {
    int entered = ew_enter();
    if (entered && from != to) {
        ew_before_close(to);
        if (ew_on()) ew_closed(to);
        else ew_reset(to);
    }
    int r = dup2(from, to);
    if (entered) {
        int saved = errno;
        ew_leave(entered);
        errno = saved;
    }
    return r;
}

static int ew_socket(int d, int t, int p) {
    int r = socket(d, t, p);
    if (r >= 0 && atomic_load_explicit(&g_ready, memory_order_acquire)) {
        int saved = errno;
        ew_reset(r);
        errno = saved;
    }
    return r;
}

static int ew_sendfile(int fd, int s, off_t off, off_t *len, struct sf_hdtr *hdtr, int flags) {
    int entered = ew_enter();
    int r = sendfile(fd, s, off, len, hdtr, flags);
    if (entered) {
        int saved = errno;
        if (ew_on() && len != NULL && *len > 0) {
            uint64_t sent = (uint64_t)*len, head = 0;
            /* Headers come from user memory (an HTTP server's response
             * head): send them; the file's bytes are only counted. */
            if (hdtr != NULL && hdtr->headers != NULL && hdtr->hdr_cnt > 0) {
                for (int i = 0; i < hdtr->hdr_cnt; i++) head += hdtr->headers[i].iov_len;
                if (head > sent) head = sent;
                ew_io(s, DIR_OUT, hdtr->headers, hdtr->hdr_cnt, (ssize_t)head);
            }
            ew_skipped(s, DIR_OUT, sent - head);
        }
        ew_leave(entered);
        errno = saved;
    }
    return r;
}

INTERPOSE(ew_read, read);
INTERPOSE(ew_read_nc, read_nc);
INTERPOSE(ew_write, write);
INTERPOSE(ew_write_nc, write_nc);
INTERPOSE(ew_readv, readv);
INTERPOSE(ew_readv_nc, readv_nc);
INTERPOSE(ew_writev, writev);
INTERPOSE(ew_writev_nc, writev_nc);
INTERPOSE(ew_recv, recv);
INTERPOSE(ew_recv_nc, recv_nc);
INTERPOSE(ew_send, send);
INTERPOSE(ew_send_nc, send_nc);
INTERPOSE(ew_recvfrom, recvfrom);
INTERPOSE(ew_recvfrom_nc, recvfrom_nc);
INTERPOSE(ew_sendto, sendto);
INTERPOSE(ew_sendto_nc, sendto_nc);
INTERPOSE(ew_recvmsg, recvmsg);
INTERPOSE(ew_recvmsg_nc, recvmsg_nc);
INTERPOSE(ew_sendmsg, sendmsg);
INTERPOSE(ew_sendmsg_nc, sendmsg_nc);
INTERPOSE(ew_accept, accept);
INTERPOSE(ew_accept_nc, accept_nc);
INTERPOSE(ew_connect, connect);
INTERPOSE(ew_connect_nc, connect_nc);
INTERPOSE(ew_close, close);
INTERPOSE(ew_close_nc, close_nc);
INTERPOSE(ew_dup2, dup2);
INTERPOSE(ew_socket, socket);
INTERPOSE(ew_sendfile, sendfile);
