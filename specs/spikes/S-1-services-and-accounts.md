# S-1 Services and accounts

**Needs:** an administrator on the Mac mini · **Blocks:** F-016, F-030

## Why

A runner must start at boot with nobody signed in, run as an account that is not the
owner's, and still give jobs what they expect: a working shell, Homebrew, Xcode's command
line tools, code signing and the iOS simulator. launchd offers several places to put such
a service and they behave differently. The specs state what must be true (RUN-30 to
RUN-36, ACC-20 to ACC-25); this spike finds the mechanism.

## Questions

Accounts:

1. What is the most dependable way to create a hidden user with no password on this
   macOS, and to delete it again completely? Which user-id range should it take, and what
   should its primary group be?
2. Can that user's home be a directory on the internal disk outside `/Users`? (S-2 asks
   the same for an external volume.)
3. Does anything on the system object to such a user over time: the login window, Setup
   Assistant, software update, FileVault?

Services:

4. A service can be loaded into the system domain with a user name, into the user's own
   domain, or into the user's graphical domain. For a hidden user who has never signed
   in, which of these can root create, and which start at boot before any login?
5. In each case that works, what does the process get? Record its user and groups, its
   environment, its session type, and whether it can reach per-user services.
6. Which service keys matter? GitHub's own runner service sets `ProcessType` to
   `Interactive` and `SessionCreate` to true ([runners/upstream.md](../runners/upstream.md)).
   Find out what each changes.
7. When the daemon bootstraps a service by hand, does it survive a restart of the Mac, or
   must the daemon load it again at each boot?
8. How does the service manager behave when the process keeps dying, and how is a stop
   delivered to the process and its children?

What jobs need, tried under each arrangement that works:

9. Does `xcodebuild` build and test a small project?
10. Does `xcrun simctl` boot a simulator and run a test in it, headless?
11. Can a job create a keychain, unlock it and sign with a certificate in it?
12. Does Homebrew work for a user who does not own the Homebrew prefix, at least for
    running installed tools?

## How

1. Create one hidden test user by each candidate method and compare the results.
2. Write a tiny program or script that records everything in question 5 to a file, and
   run it as a service under each arrangement in question 4.
3. Restart the Mac without signing in, wait, then sign in and read what was recorded.
4. Run the checks in questions 9 to 12 as a service under the arrangement that looks
   best, and under the runner-up.
5. Remove every test user, service and file.

## Answers wanted

- The arrangement Fartlek should use for a headless runner, with the exact property list.
- The method for creating and deleting a managed account, as a sequence of steps.
- A list of what a headless runner under a managed account cannot do, so the
  documentation can say so and `doctor` can explain it.
