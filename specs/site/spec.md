# Site

**Status:** draft for review · **Capability:** `site`

The website at fartlek.nickjones.app. It tells people what Fartlek is and gets them to
their first runner. It is no part of the program (D-018).

## What it says

- **SITE-1** The first screen says what Fartlek is, for whom, and shows the command that
  installs it. A button copies that command. It can be selected and copied without the
  button too.
- **SITE-2** The front page is for developers. It says why somebody would want Fartlek, shows
  what the terminal interface looks like, and goes from installing to a first runner in the
  fewest commands. It links to the README for everything else, and does not repeat it. At the
  end it says who made Fartlek, and links to https://nickjones.tech/.
- **SITE-3** The site claims only what Fartlek does today. It says what it needs: a Mac with
  Apple silicon. It says that releases are alphas for now.
- **SITE-4** Commands on the site are the ones in the README, word for word.

## Diagrams

The front page explains with diagrams that move, so that a glance is enough.

- **SITE-13** There is a diagram for each of these: how jobs reach the runners of one Mac,
  how jobs are kept apart from the Mac and from each other, where GitHub's credentials go,
  what each command of the first setup makes, and how somebody sees that a runner needs them.
- **SITE-14** A diagram shows one thing, and can be understood standing still. The words
  beside it say the same, so nobody has to see it, or see it move, to know what it says. What
  is only there for the movement is hidden from a screen reader.
- **SITE-15** What a diagram shows is what the specs say Fartlek does, in a published release
  (SITE-3). What is not promised is said beside it, or linked from there.
- **SITE-16** A button at each diagram stops the movement, and starts it again, for all of
  them. Diagrams stand still without JavaScript, and until they are asked to move for
  somebody who asked their system for less motion. One that is out of sight does not move.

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

- **SITE-9** It loads nothing from anybody else: no fonts, no scripts, no analytics. It sets
  no cookies. A visitor's browser is told to refuse anything of the kind.
- **SITE-10** Everything can be read and every link works without JavaScript.
- **SITE-11** It can be used with a keyboard and with a screen reader, on a phone and on a
  wide screen, in light and in dark. Text meets the contrast of WCAG 2.2, level AA.
- **SITE-12** Colours, type, the logo and the icon come from `brand/`. The site has none of
  its own.

## Out of scope

- Documentation beyond the first runner. The README has it, and a second copy would go out
  of date.
- A blog, a newsletter, and counting visitors.

## To be checked

- That `nickjones.app` is a zone in Nick's Cloudflare account. A Worker can have an address
  there only if it is.
- That Workers Builds gives a build in `site/` the whole repository, so that it can read
  `brand/`.
