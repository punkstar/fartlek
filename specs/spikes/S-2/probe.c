// Spike S-2: tries to use a directory, by itself and through programs that it starts, and says what
// the system answered. Usage: probe <directory> [seconds]
// With seconds, it only looks once a second whether the directory is there, for that long.
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#ifndef BUILD
#define BUILD "first"
#endif

extern char **environ;

static void say(const char *who, const char *what, int failed) {
  printf("%s %s: %s\n", who, what, failed ? strerror(failed) : "works");
  fflush(stdout);
}

static int list(const char *dir) {
  DIR *open = opendir(dir);
  if (!open) return errno;
  errno = 0;
  while (readdir(open)) {
  }
  int failed = errno;
  closedir(open);
  return failed;
}

static void use(const char *who, const char *dir) {
  char path[1024], text[8] = "";
  snprintf(path, sizeof path, "%s/fartlek-spike-%d", dir, getpid());
  say(who, "lists", list(dir));
  int file = open(path, O_CREAT | O_EXCL | O_RDWR | O_NOFOLLOW, 0600);
  say(who, "creates", file < 0 ? errno : 0);
  if (file < 0) return;
  say(who, "writes", write(file, "hello", 5) == 5 ? 0 : errno);
  say(who, "reads", pread(file, text, 5, 0) == 5 ? 0 : errno);
  close(file);
  say(who, "deletes", unlink(path) ? errno : 0);
}

static void watch(const char *dir, int seconds) {
  char before[256] = "";
  for (; seconds > 0; seconds--, sleep(1)) {
    int failed = list(dir);
    const char *now = failed ? strerror(failed) : "there";
    if (!strcmp(before, now)) continue;
    char at[32];
    time_t clock = time(NULL);
    strftime(at, sizeof at, "%Y-%m-%d %H:%M:%S", localtime(&clock));
    printf("%s %s\n", at, now);
    fflush(stdout);
    snprintf(before, sizeof before, "%s", now);
  }
}

int main(int count, char **arguments) {
  if (count < 2) return 64;
  char *dir = arguments[1];
  if (count > 2 && !strcmp(arguments[2], "child")) {
    use("child", dir);
    // What a job's shell does, two programs further down. The child becomes the shell, as `exec` does.
    char *shell[] = {"/bin/bash", "-c",
                     "/bin/ls \"$1\" >/dev/null && echo 'shell lists: works'; f=\"$1/fartlek-spike-shell\"; "
                     "echo hello >\"$f\" && /bin/cat \"$f\" >/dev/null && /bin/rm \"$f\" && "
                     "echo 'shell writes and reads: works'",
                     "bash", dir, NULL};
    execv(shell[0], shell);
    return 1;
  }
  if (count > 2) {
    watch(dir, atoi(arguments[2]));
    return 0;
  }
  printf("build %s, user %d\n", BUILD, getuid());
  use("program", dir);
  char *child[] = {arguments[0], dir, "child", NULL};
  pid_t process;
  int status, failed = posix_spawn(&process, child[0], NULL, NULL, child, environ);
  if (failed)
    say("child", "starts", failed);
  else
    waitpid(process, &status, 0);
  printf("finished\n");
  return 0;
}
