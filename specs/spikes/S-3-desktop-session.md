# S-3 Desktop session

**Needs:** an administrator on the Mac mini, a screen or screen sharing, and a second
user who can sign in · **Blocks:** the `gui` spec and milestone M6

## Why

GUI access is wanted after the MVP, but its answer shapes the account model now: if a
desktop session needs a real user who can sign in, the MVP must support existing
accounts properly from the start. The outline in [gui/spec.md](../gui/spec.md) lists what
is believed. This spike checks it.

## Questions

1. Can root place a service into a signed-in user's graphical domain, and does that
   service then show a window on that user's desktop?
2. Does the graphical domain exist when the user is signed in through fast user switching
   but is not the one on screen? Through screen sharing as that user? After the screen
   locks?
3. What does the daemon see when that user signs in and signs out, so that it can start
   and stop the service at the right moments?
4. With the service running in that session, does an Xcode UI test pass? Does the iOS
   simulator show its window and pass a UI test?
5. Can automatic login be turned on for that user on this Mac? What stops it: FileVault,
   a managed setting, something else?
6. After a restart with automatic login on, how long until the session is ready, and is
   the external volume mounted by then?
7. With two services in the same session each running a UI test, how do they interfere?
8. Can a job in that session reach anything of another signed-in user's desktop? It must
   not.

## How

1. Use an existing test user who can sign in, or create one in System Settings.
2. Write a tiny program that opens a window and records whether it could, and run it as
   a service under each condition in questions 1 and 2.
3. Run a small Xcode project's UI tests from a service in the session for question 4.
4. Try automatic login and restart for questions 5 and 6.
5. Remove the test services and, if one was created, the test user.

## Answers wanted

- Whether the outline's design holds, and the exact arrangement for a runner with a
  desktop.
- The cheapest dependable way to keep a desktop session alive on a headless Mac, and what
  it costs in security.
- Anything that should change in the account model before the MVP ships.
