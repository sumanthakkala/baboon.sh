// The TCP ports a process has a listening socket on, read from its file descriptors.
//
// This one read is in C because it needs `struct socket_fdinfo` from <sys/proc_info.h>, which
// the Rust `libc` crate does not carry; declaring that layout by hand would be a guess about a
// kernel structure. Everything else the process scanner reads goes through `libc` in Rust.

#include <arpa/inet.h>
#include <libproc.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/proc_info.h>

// Writes up to `capacity` ports into `out` and returns how many were written. Ports may repeat
// (one socket per address family); the caller sorts and removes duplicates.
int baboon_listening_ports(int pid, int *out, int capacity) {
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0) return 0;
    int count = bytes / (int)sizeof(struct proc_fdinfo) + 8;
    struct proc_fdinfo *fds = calloc((size_t)count, sizeof(struct proc_fdinfo));
    if (!fds) return 0;
    int got = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, count * (int)sizeof(struct proc_fdinfo));
    int written = 0;
    for (int i = 0; got > 0 && i < got / (int)sizeof(struct proc_fdinfo) && written < capacity; i++) {
        if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo info;
        int read = proc_pidfdinfo(pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &info, sizeof info);
        if (read <= 0 || info.psi.soi_kind != SOCKINFO_TCP) continue;
        if (info.psi.soi_proto.pri_tcp.tcpsi_state != TSI_S_LISTEN) continue;
        int port = ntohs((uint16_t)info.psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport);
        if (port > 0) out[written++] = port;
    }
    free(fds);
    return written;
}

// Where descriptor `fd` of `pid` goes: 0 nothing known, 1 a vnode (its path in `path`),
// 2 a pipe, 3 a socket. Same-user processes only; no privilege, no subprocess.
int baboon_fd_destination(int pid, int fd, char *path, int capacity) {
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (bytes <= 0) return 0;
    int count = bytes / (int)sizeof(struct proc_fdinfo) + 8;
    struct proc_fdinfo *fds = calloc((size_t)count, sizeof(struct proc_fdinfo));
    if (!fds) return 0;
    int got = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, count * (int)sizeof(struct proc_fdinfo));
    int kind = 0;
    for (int i = 0; got > 0 && i < got / (int)sizeof(struct proc_fdinfo); i++) {
        if (fds[i].proc_fd != fd) continue;
        if (fds[i].proc_fdtype == PROX_FDTYPE_VNODE) {
            struct vnode_fdinfowithpath info;
            if (proc_pidfdinfo(pid, fd, PROC_PIDFDVNODEPATHINFO, &info, sizeof(info)) > 0) {
                strlcpy(path, info.pvip.vip_path, (size_t)capacity);
                kind = 1;
            }
        } else if (fds[i].proc_fdtype == PROX_FDTYPE_PIPE) {
            kind = 2;
        } else if (fds[i].proc_fdtype == PROX_FDTYPE_SOCKET) {
            kind = 3;
        }
        break;
    }
    free(fds);
    return kind;
}
