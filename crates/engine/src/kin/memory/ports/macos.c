// libc exposes proc_pidfdinfo but not Darwin's socket_fdinfo layout. Leave
// that ABI to the SDK; pass only a port number or a status back to Rust.
#include <arpa/inet.h>
#include <libproc.h>
#include <sys/proc_info.h>
#include <sys/socket.h>

int herdr_listener_port(int pid, int fd) {
    struct socket_fdinfo info = {0};
    if (proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, &info, sizeof(info)) != sizeof(info))
        return -1;
    const struct socket_info *socket = &info.psi;
    if (socket->soi_kind != SOCKINFO_TCP || socket->soi_protocol != IPPROTO_TCP ||
        socket->soi_type != SOCK_STREAM || socket->soi_proto.pri_tcp.tcpsi_state != TSI_S_LISTEN)
        return 0;
    const struct in_sockinfo *local = &socket->soi_proto.pri_tcp.tcpsi_ini;
    if (socket->soi_family == AF_INET) {
        uint32_t v4 = ntohl(local->insi_laddr.ina_46.i46a_addr4.s_addr);
        if (v4 != INADDR_ANY && (v4 >> 24) != 127)
            return 0;
    } else if (socket->soi_family == AF_INET6) {
        const struct in6_addr *ip = &local->insi_laddr.ina_6;
        if (!IN6_IS_ADDR_LOOPBACK(ip) && !IN6_IS_ADDR_UNSPECIFIED(ip) &&
            !(IN6_IS_ADDR_V4MAPPED(ip) && ip->s6_addr[12] == 127))
            return 0;
    } else {
        return 0;
    }
    return ntohs((uint16_t)local->insi_lport);
}
