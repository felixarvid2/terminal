// Local SSH stand-in. Keep the same process group and argv as a real client.
// The Python child only relays a second, local PTY. No network is involved.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    if (!strcmp(argv[1], "-G")) {
        puts("sessiontype default\nrequesttty auto\nremotecommand none");
        return 0;
    }
    FILE *f = fopen(getenv("CALLS"), "a");
    if (!f) return 3;
    for (int i = 1; i < argc-1; ++i) fprintf(f, "%s ", argv[i]);
    fprintf(f, "dir=%s\n", getenv("AIT_SSH_DIRECTORY") ?: "");
    fclose(f);
    if (strcmp(argv[1], "-t")) return 0;
    pid_t pid = fork();
    if (pid == 0) {
        execlp("python3", "python3", "-c",
               "import os,pty,sys\n"
               "os.environ['HOME']+='/server'\n"
               "os.environ.pop('AIT_SSH',None)\n"
               "os.chdir(os.environ['HOME'])\n"
               "sys.exit(os.waitstatus_to_exitcode(pty.spawn(['sh','-c',sys.argv[-1]])))",
               argv[argc-1], (char *)NULL);
        _exit(127);
    }
    int status;
    if (pid < 0 || waitpid(pid, &status, 0) < 0) return 1;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 1;
}
