# Security policy

Fartlek runs a daemon as root and starts jobs that other people may have written, so
reports about its security are very welcome.

## Report a vulnerability

**Please do not open a public issue or pull request.** Report it privately on GitHub instead:

**[Report a vulnerability](https://github.com/punkstar/fartlek/security/advisories/new)**

Only you and the maintainer can read the report. It helps to say:

- what somebody can do with it, and what they need to have first, such as a job on a runner
  or a user on the Mac;
- the steps that show it, as few as possible;
- the version of Fartlek (`fartlek version`) and of macOS;
- whether it is already public, or known to anybody else.

Take tokens, keys and the names of private repositories out of logs before you attach them.

## What happens next

One person looks after Fartlek, so no response time is promised. You will be told whether the
report is accepted, and why if it is not. The fix and its details are worked out with you in the
private report. They are published together as a security advisory, which credits you unless you
would rather it did not. Please keep the problem private until then. There is no bug bounty.

## Supported versions

Only the [newest release](https://github.com/punkstar/fartlek/releases) gets security fixes,
alphas included. Older ones are not patched. To upgrade:

```sh
brew upgrade punkstar/tap/fartlek
sudo fartlek daemon install
```

## What counts as a vulnerability

Anything that breaks one of these promises:

- A job cannot become root, or another user, through anything that Fartlek set up.
- A job cannot use the daemon's socket. Only root and the Mac's administrators can.
- A job cannot read or change the files of runners that have a different account.
- A job in a Linux runner cannot get out of its virtual machine, leave anything behind for the
  next job, or reach the Mac or private addresses on your network.
- Your GitHub token, or the key of a GitHub App, is never printed, logged or put in a command line.
  The daemon never stores a token, and only the service that holds the App's key, and root, can
  read that key.
- The metrics page cannot be used to change anything.
- Fartlek installs GitHub's runner only if its checksum is right, and uses a Linux image only if
  its signature is.

Problems in how releases and the Linux image are built and signed count too, as do problems in
[the fallback action](actions/runner-fallback/README.md) and in the website.

## What does not

These are known limits, not vulnerabilities:

- **A job can do whatever its user can.** On macOS, an account of its own keeps files and rights
  apart. It is not a sandbox: jobs share the Mac's network, processor and memory. Do not run
  workflows from people you do not trust. GitHub
  [advises against](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)
  runners of your own for public repositories, where anybody can open a pull request.
- **Runners that share an account are not kept apart.** Give them different accounts if one must
  not reach the other.
- **A runner with a desktop (`--gui`) reaches everything that is open in its user's session.**
- **Administrators of the Mac have full control of Fartlek**, and through it of its runners.
- **A Linux job can send what it was given to any public address**, secrets included. The README
  lists [what else is not promised](README.md#what-a-job-can-and-cannot-do).
- **The metrics page has no password.** It is off until you turn it on, and only programs on the
  Mac can read it unless you choose another address.

Report a flaw in GitHub's runner [to GitHub](https://github.com/actions/runner/security/policy),
and one in macOS [to Apple](https://security.apple.com). If Fartlek makes either of them worse,
report it here too.
