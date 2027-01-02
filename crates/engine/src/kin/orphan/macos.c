// Use the SDK layout of kinfo_proc and the descriptor table. No paths,
// environment, arguments or descriptor contents are needed.
#include <sys/types.h>
#include <sys/sysctl.h>
#include <sys/proc_info.h>
#include <libproc.h>
#include <signal.h>
#include <unistd.h>

int native_detached(pid_t pid) {
    struct kinfo_proc info;
    size_t size = sizeof(info);
    int query[] = { CTL_KERN, KERN_PROC, KERN_PROC_PID, pid };
    if (sysctl(query, 4, &info, &size, NULL, 0) != 0 ||
        size != sizeof(info) || info.kp_proc.p_pid != pid ||
        info.kp_eproc.e_ucred.cr_uid != geteuid()) {
        return -1;
    }
    if ((info.kp_proc.p_sigignore & sigmask(SIGHUP)) == 0) {
        return 0;
    }
    struct proc_fdinfo fds[64];
    int bytes = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, fds, sizeof(fds));
    if (bytes <= 0 || bytes % sizeof(fds[0]) != 0) {
        return -1;
    }
    for (size_t i = 0; i < bytes / sizeof(fds[0]); ++i) {
        if (fds[i].proc_fd >= 0 && fds[i].proc_fd <= 2 &&
            fds[i].proc_fdtype != PROX_FDTYPE_VNODE) {
            return 0;
        }
    }
    return 1;
}
