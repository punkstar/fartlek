# Site

**Status:** accepted · **Capability:** `site`

The website at fartlek.nickjones.app. It tells people what Fartlek is and gets them to
their first runner. It is no part of the program (D-018).

## What it says

- **SITE-1** The first screen says what Fartlek is, for whom, and shows the command that
  installs it. A button copies that command. It can be selected and copied without the
  button too.
- **SITE-18** The first screen says that Fartlek runs macOS jobs and Linux jobs, and what each kind
  gets. What it does for Mac jobs, with Xcode, simulators and UI tests, comes before what it does
  for Linux jobs. Each kind has a section that shows the `runs-on` line for it.
- **SITE-2** The front page is for developers. It says why somebody would want Fartlek, shows
  what the terminal interface looks like, and goes from installing to a first runner in the
  fewest commands. It links to the README for everything else, and does not repeat it. At the
  end it says who made Fartlek, and links to https://nickjones.tech/.
- **SITE-3** The site claims only what Fartlek does today. It says what it needs: a Mac with
  Apple silicon. It says that releases are alphas for now.
- **SITE-4** Commands on the site are the ones in the README, word for word.

## The scenes

The front page is a love letter to the web: pictures in three dimensions, beautiful enough to
stay for, and clear enough that a glance is enough, on a page that scrolls as any other.

- **SITE-13** There is a section, with a scene of its own, for each of these: how jobs reach the
  runners of one Mac, what a Mac job with Xcode can do, how jobs are kept apart from the Mac and
  from each other, where GitHub's credentials go, what each command of the first setup makes, and
  how somebody sees that a runner needs them.
- **SITE-14** A scene shows one thing, and can be understood standing still. The words beside it
  say the same, so nobody has to see it, or see it move, to know what it says. Where it cannot
  be drawn there is a still picture of it, described in words. The scene itself is hidden from
  a screen reader.
- **SITE-15** What a scene shows is what the specs say Fartlek does, in a published release
  (SITE-3). What is not promised is said beside it, or linked from there.
- **SITE-16** The page belongs to the reader's own scrolling. Nothing is pinned but the
  list of contents (SITE-19), nothing snaps, and no scene moves because of how far the page was
  scrolled. A scene plays once when somebody
  gets to it, for less than five seconds, and then stands still, so nothing needs a button that
  stops it. It is ready to play again once it has gone well out of sight. For somebody who asked
  their system for less motion, each scene is a picture that stands still.
- **SITE-17** A scene never stands in the way of the words. They can be read before it is there.
  They stand in front of it on a wide screen, and below it on a phone.
- **SITE-19** From the end of the first screen on, a list of contents stays at the top: Mac jobs,
  Linux jobs, Terminal, Isolation, Setup, Self-healing, Monitoring, in the order of the page. It
  marks the part that the reader is in. It follows the scrolling and never steers it: only a
  press on one of its links goes anywhere.
- **SITE-20** The terminal interface is shown alive, in the window of a terminal app: runners take
  jobs and finish them, and times count. It is laid out as the program does it (TUI-10, TUI-20 to
  TUI-22, TUI-30, TUI-31), in its words, and its names are made up. By itself it goes from screen
  to screen, and only while it can be seen. Somebody can take it over with a tap, a click or the
  program's own keys, and it then goes only where they say. `q` quits it, and it stands still,
  so it needs no button that stops it. For less motion it stands still until somebody uses it, and
  without JavaScript it is a picture.

## Where it is and how it gets there

- **SITE-5** The site is at `https://fartlek.nickjones.app`, and at no other address that
  search engines are told about.
- **SITE-6** A Cloudflare Worker serves it, as files that were made when the site was built.
  No code runs for a visit, until a page needs some.
- **SITE-7** What is on `main` is what is published. Cloudflare builds it from there (D-019),
  and nobody publishes from their own machine.
- **SITE-8** An address that does not exist gets a page that says so, with the status 404 and
  a way back.

## How it behaves

- **SITE-9** It counts visits with Umami at `t.nickjones.app`, which is Nick's own. It loads that one
  script from there, and the script sends the counts there. Nothing else comes from another
  address: no fonts, no other scripts, no analytics of another company. It sets no cookies. A
  visitor's browser is told to refuse anything else of the kind.
- **SITE-10** Everything can be read and every link works without JavaScript.
- **SITE-11** It can be used with a keyboard and with a screen reader, on a phone and on a
  wide screen. A section of the front page has a ground of its own, pink, light or dark, and
  everything else follows the reader's light or dark. Text meets the contrast of WCAG 2.2, level AA.
- **SITE-12** Colours, type, the logo and the icon come from `brand/`. The site has none of
  its own.

## Out of scope

- Documentation beyond the first runner. The README has it, and a second copy would go out
  of date.
- A blog and a newsletter.

## To be checked

- That Workers Builds gives a build in `site/` the whole repository, so that it can read
  `brand/`.
