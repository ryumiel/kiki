#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <poll.h>
#include <pwd.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/acl.h>
#include <sys/mount.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

static int safe_acl(const char *path) {
    acl_t acl = acl_get_link_np(path, ACL_TYPE_EXTENDED);
    if (!acl) return errno == ENOENT ? 0 : errno;
    acl_entry_t entry;
    int which = ACL_FIRST_ENTRY;
    int error = 0;
    for (;;) {
        if (acl_get_entry(acl, which, &entry)) {
            if (errno != EINVAL) error = errno;
            break;
        }
        acl_tag_t tag;
        if (acl_get_tag_type(entry, &tag) || tag != ACL_EXTENDED_DENY) {
            error = EACCES;
            break;
        }
        which = ACL_NEXT_ENTRY;
    }
    acl_free(acl);
    return error;
}

static int safe_directory(const char *path, int private) {
    struct stat info;
    if (lstat(path, &info)) return errno;
    uid_t uid = geteuid();
    if (!S_ISDIR(info.st_mode) || (info.st_uid != 0 && info.st_uid != uid) ||
        (info.st_mode & 0022) || (private && (info.st_uid != uid || (info.st_mode & 0777) != 0700)))
        return EACCES;
    return safe_acl(path);
}

static int control_address(struct sockaddr_un *address) {
    struct passwd account, *found = NULL;
    char buffer[16384];
    int error = getpwuid_r(geteuid(), &account, buffer, sizeof(buffer), &found);
    if (error) return error;
    if (!found || account.pw_uid != geteuid() || !account.pw_dir ||
        account.pw_dir[0] != '/' || !account.pw_dir[1]) return EACCES;
    int count = snprintf(address->sun_path, sizeof(address->sun_path), "%s/Library/KikiRio/control.sock", account.pw_dir);
    if (count < 0 || count >= (int)sizeof(address->sun_path)) return ENAMETOOLONG;
    address->sun_family = AF_UNIX;
    address->sun_len = SUN_LEN(address);
    return 0;
}

static int verify_path(struct sockaddr_un *address, struct stat *socket_info) {
    int error = safe_directory("/", 0);
    if (error) return error;
    char *path = address->sun_path;
    for (char *slash = strchr(path + 1, '/'); slash; slash = strchr(slash + 1, '/')) {
        int private = !strcmp(slash + 1, "control.sock");
        *slash = '\0';
        error = safe_directory(path, private);
        if (!error && private) {
            struct statfs fs;
            if (statfs(path, &fs)) error = errno;
            else if (!(fs.f_flags & MNT_LOCAL)) error = EACCES;
        }
        *slash = '/';
        if (error) return error;
    }
    if (lstat(path, socket_info)) return errno;
    if (!S_ISSOCK(socket_info->st_mode) || socket_info->st_uid != geteuid() ||
        (socket_info->st_mode & 0777) != 0600) return EACCES;
    return safe_acl(path);
}

static int connect_control(int fd, const struct sockaddr_un *address) {
    if (!connect(fd, (const struct sockaddr *)address, address->sun_len)) return 0;
    if (errno != EINPROGRESS) return errno;
    struct pollfd waiting = {.fd = fd, .events = POLLOUT};
    int ready = poll(&waiting, 1, 100);
    if (ready <= 0) return ready == 0 ? ETIMEDOUT : errno;
    int error = 0;
    socklen_t length = sizeof(error);
    if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length)) return errno;
    return error;
}

// The caller owns the connected FD and must verify it before using it.
int kiki_rio_connect_control(uint64_t identity[2], char *path, size_t capacity) {
    struct sockaddr_un address = {0};
    struct stat before;
    int error = control_address(&address);
    if (!error) error = verify_path(&address, &before);
    if (error) return -error;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -errno;
    if (fcntl(fd, F_SETFD, FD_CLOEXEC) || fcntl(fd, F_SETFL, O_NONBLOCK)) {
        error = errno;
    } else {
        error = connect_control(fd, &address);
    }
    if (error) {
        close(fd);
        return -error;
    }
    if (strlcpy(path, address.sun_path, capacity) >= capacity) {
        close(fd);
        return -ENAMETOOLONG;
    }
    identity[0] = (uint64_t)before.st_dev;
    identity[1] = (uint64_t)before.st_ino;
    return fd;
}

int kiki_rio_verify_control(int fd, const uint64_t identity[2], const char *path, pid_t *peer) {
    struct sockaddr_un address = {0};
    if (strlcpy(address.sun_path, path, sizeof(address.sun_path)) >= sizeof(address.sun_path))
        return ENAMETOOLONG;
    struct stat after;
    int error = verify_path(&address, &after);
    if (!error && (identity[0] != (uint64_t)after.st_dev ||
                   identity[1] != (uint64_t)after.st_ino)) error = EACCES;
    uid_t uid = (uid_t)-1;
    gid_t gid = (gid_t)-1;
    socklen_t length = sizeof(*peer);
    if (!error && (getpeereid(fd, &uid, &gid) ||
                  getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, peer, &length))) error = errno;
    if (!error && (uid != geteuid() || length != sizeof(*peer) || *peer <= 0)) error = EACCES;
    return error;
}

static int matches_tuple(const struct socket_info *socket,
                         const struct sockaddr_storage *local,
                         const struct sockaddr_storage *remote) {
    if (socket->soi_kind != SOCKINFO_TCP || socket->soi_type != SOCK_STREAM ||
        socket->soi_family != local->ss_family || local->ss_family != remote->ss_family ||
        socket->soi_proto.pri_tcp.tcpsi_state != TSI_S_ESTABLISHED) return 0;
    const struct in_sockinfo *ip = &socket->soi_proto.pri_tcp.tcpsi_ini;
    if (local->ss_family == AF_INET) {
        const struct sockaddr_in *client = (const struct sockaddr_in *)local;
        const struct sockaddr_in *server = (const struct sockaddr_in *)remote;
        return ip->insi_lport == server->sin_port && ip->insi_fport == client->sin_port &&
               ip->insi_laddr.ina_46.i46a_addr4.s_addr == server->sin_addr.s_addr &&
               ip->insi_faddr.ina_46.i46a_addr4.s_addr == client->sin_addr.s_addr;
    }
    if (local->ss_family == AF_INET6) {
        const struct sockaddr_in6 *client = (const struct sockaddr_in6 *)local;
        const struct sockaddr_in6 *server = (const struct sockaddr_in6 *)remote;
        return ip->insi_lport == server->sin6_port && ip->insi_fport == client->sin6_port &&
               !memcmp(&ip->insi_laddr.ina_6, &server->sin6_addr, sizeof(struct in6_addr)) &&
               !memcmp(&ip->insi_faddr.ina_6, &client->sin6_addr, sizeof(struct in6_addr));
    }
    return 0;
}

int kiki_rio_verify_tcp_peer(int tcp, pid_t peer) {
    struct sockaddr_storage local = {0}, remote = {0};
    socklen_t local_size = sizeof(local), remote_size = sizeof(remote);
    if (getsockname(tcp, (struct sockaddr *)&local, &local_size) ||
        getpeername(tcp, (struct sockaddr *)&remote, &remote_size)) return -errno;
    struct proc_fdinfo entries[512];
    int bytes = proc_pidinfo(peer, PROC_PIDLISTFDS, 0, entries, sizeof(entries));
    if (bytes <= 0) return -(errno ? errno : EACCES);
    if (bytes >= (int)sizeof(entries) || bytes % (int)sizeof(entries[0])) return -EOVERFLOW;
    for (size_t i = 0; i < (size_t)bytes / sizeof(entries[0]); ++i) {
        if (entries[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
        struct socket_fdinfo fd = {0};
        int size = proc_pidfdinfo(peer, entries[i].proc_fd, PROC_PIDFDSOCKETINFO, &fd, sizeof(fd));
        if (size == (int)sizeof(fd) && matches_tuple(&fd.psi, &local, &remote)) return 1;
    }
    return 0;
}
