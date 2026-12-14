#include <seccomp.h>
#include <errno.h>
#include <unistd.h>

// Retain namespace, mount, ptrace and ioctl for Nix, crun, debugging and KVM.
int main(void) {
    const int denied[] = {
        SCMP_SYS(kexec_load), SCMP_SYS(kexec_file_load), SCMP_SYS(reboot),
        SCMP_SYS(init_module), SCMP_SYS(finit_module), SCMP_SYS(delete_module),
        SCMP_SYS(swapon), SCMP_SYS(swapoff), SCMP_SYS(acct),
        SCMP_SYS(iopl), SCMP_SYS(ioperm), SCMP_SYS(open_by_handle_at)
    };
    scmp_filter_ctx filter = seccomp_init(SCMP_ACT_ALLOW);
    if (!filter) return 1;
    for (unsigned i = 0; i < sizeof denied / sizeof *denied; i++)
        if (seccomp_rule_add(filter, SCMP_ACT_ERRNO(EPERM), denied[i], 0)) return 1;
    return seccomp_export_bpf(filter, STDOUT_FILENO) != 0;
}
