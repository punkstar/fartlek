# Site

**Status:** draft for review · **Capability:** `site`

The website at fartlek.nickjones.app. It tells people what Fartlek is and gets them to
their first runner. It is no part of the program (D-018).

## What it says

- **SITE-1** The first screen says what Fartlek is, for whom, and shows the command that
  installs it. A button copies that command. It can be selected and copied without the
  button too.
- **SITE-2** The front page says why somebody would want Fartlek, shows what the terminal
  interface looks like, and goes from installing to a first runner in the fewest commands.
  It links to the README for everything else, and does not repeat it.
- **SITE-3** The site claims only what Fartlek does today. It says what it needs: a Mac with
  Apple silicon. It says that releases are alphas for now.
- **SITE-4** Commands on the site are the ones in the README, word for word.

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
