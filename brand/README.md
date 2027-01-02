# The Fartlek brand

How Fartlek looks and sounds wherever a person meets it: the site, the README, a release
note, a talk. The terminal interface has [a spec of its own](../specs/tui/spec.md), and
this guide follows it.

![Stop renting Macs.](logo/social.png)

## The idea

Fartlek is Swedish for "speed play". A runner goes easy, then fast, then easy again, as the
ground and the mood suggest. CI runners do the same: long quiet stretches, then everything
at once.

So the brand has one idea, **changing pace**, and shows it in three places:

- **The headline** changes width, from one line to the next.
- **The mark** is an *f* made of three lanes of a running track, crossed by a finish line.
  Several runners go round it side by side, which is what the program is for.
- **The pages** alternate. A loud pink field, then calm ground where a person can read.

It is a running brand without a running figure. No shoes, stopwatches or silhouettes of
people, and no robots either.

## The name

- In a sentence it is **Fartlek**, with a capital. The command is `fartlek`, in code type.
- The wordmark is in small letters, and is a drawing. Never type it out in a font.
- The wordmark's letters come from the terminal: JetBrains Mono, as heavy as it gets, where
  every letter has the same room. Its letters are never stretched or squeezed.
- Never break the word or colour part of it. English readers will see the first four letters
  by themselves soon enough, and need no help.
- When a page says what the word means, once is enough: "Swedish for speed play".

## The logo

| File | Use it for |
|---|---|
| [`lockup.svg`](logo/lockup.svg), `-on-dark`, `-on-pink` | The first choice, wherever the name is not already there |
| [`mark.svg`](logo/mark.svg), `-on-dark`, `-on-pink` | Where the name is already nearby |
| [`wordmark.svg`](logo/wordmark.svg), `-on-dark` | Where the mark is already nearby |
| [`mark-one-ink.svg`](logo/mark-one-ink.svg), [`wordmark-one-ink.svg`](logo/wordmark-one-ink.svg) | Print, engraving, or inline in a page, where they take the text's colour |
| [`favicon.svg`](logo/favicon.svg) | Browser tabs and anything of 32 px or less. It has two lanes, because three run together |
| [`icon.svg`](logo/icon.svg), [`apple-touch-icon.png`](logo/apple-touch-icon.png) | Square icons that a system rounds itself |
| [`social.png`](logo/social.png) | Link previews, 1200 × 630 |

- Keep space around it as wide as the mark's crossing line is long, divided by two.
- The lockup is at least 24 px high, and the mark at least 24 px. Below that, use the favicon.
- Do not turn it, outline it, put a shadow on it, or change its colours. Do not put it on a
  photograph.

## Colour

Three colours are the brand. They are the same in light and dark.

| Token | Value | Name and part |
|---|---|---|
| `--pink` | `#ff94c4` | **Bib pink**, the race number seen from across a field. Large areas, or one button. Never small text on a light ground |
| `--spruce` | `#0f2f2a` | **Spruce**, the forest the first fartleks were run in. Text, and what stands on pink |
| `--birch` | `#f7faf4` | **Birch**. The light ground, and text on spruce |

Pages are built from roles, which change with the theme:

| Role | Light | Dark | For |
|---|---|---|---|
| `--ground` | `#f7faf4` | `#0b211d` | The page |
| `--raised` | `#e6ede2` | `#14362f` | A band or a table heading that stands apart |
| `--ink` | `#0f2f2a` | `#f1f6ed` | Text |
| `--quiet` | `#4a635c` | `#a3b8b0` | Text that matters less |
| `--line` | `#c3d0c4` | `#2a4e46` | Rules between things. Decoration only |
| `--edge` | `#6d857c` | `#6f8f85` | The edge of something that can be used |
| `--action` | `#0f2f2a` | `#ff94c4` | The one main button |
| `--on-action` | `#f7faf4` | `#0f2f2a` | Text on it |

`data-theme="pink"` makes a pink field. A page has one or two, the first at the top.

### Colours that mean something

These are the states of a runner, as in the terminal (TUI-10). They mean nothing else.

| State | Symbol | Token | Light | Dark |
|---|---|---|---|---|
| idle | `●` | `--state-idle` | `#17713a` | `#62d58c` |
| busy | `◆` | `--state-busy` | `#1f5bcc` | `#86b8ff` |
| blocked | `▲` | `--state-blocked` | `#875300` | `#f4ba42` |
| failed | `✗` | `--state-failed` | `#bd2718` | `#ff8371` |
| stopped | `○` | `--state-stopped` | `#4a635c` | `#a3b8b0` |

- **Amber means that a person is needed** (TUI-11), on the site too. It is never a highlight.
- **A state is always a symbol and a word as well.** Nothing depends on colour alone.
- **Pink is never a state.** That is why it is the brand's colour: green, blue, amber and red
  were taken.
- **The brand stops at the terminal.** The program uses the colours its user chose for their
  terminal (TUI-7). Do not make it pink.

Text reaches 4.5 : 1 against `--ground` and `--raised`, or against `--action` for
`--on-action`. `--edge` reaches 3 : 1 against `--ground`. A new value has to do the same.

## Type

| Face | For | Token |
|---|---|---|
| **Anybody**, 700 | Headlines, and nothing smaller than 28 px | `--font-display` |
| **Hanken Grotesk**, 400 and 650 | Everything a person reads | `--font-text` |
| **JetBrains Mono**, 400 to 700 | Commands, paths, the terminal | `--font-mono` |

| Token | Size | For |
|---|---|---|
| `--text-hero` | 32 to 112 px | The one headline on a pink field |
| `--text-title` | 32 to 52 px | The heading of a section, at a width of 115% |
| `--text-heading` | 24 px, Hanken Grotesk 650 | A heading inside a section |
| `--text-lead` | 21 px | The paragraph below the hero |
| `--text-body` | 17 px | Text, at most `--measure` wide |
| `--text-small`, `--text-mono` | 15 px | Notes, commands. Nothing is smaller, but for the living terminal on a phone |

**The headline changes pace.** It has two short lines, one narrow and tall, one wide and low,
that end at the same place:

```html
<h1 class="ft-hero">
  <span class="narrow">Stop renting</span>
  <span class="wide">Macs.</span>
</h1>
```

```css
.narrow { --width: 60%; --size: 1.21em; }
.wide { --width: 150%; }
```

The two rules belong to the page, in its stylesheet: the site's security policy refuses
`style="…"` in the markup.

For other words, set the widths first and then change `--size` until the lines are equally
long. The longer one may be up to 7.2 times as wide as `--text-hero`, or it leaves a phone's
screen. Only the hero does this, once on a page.

**Beside the scene the headline is even.** Where the track opens the page, as on the site, the
picture changes pace and the headline stands still: one width, 115%, as in
`ft-title`.

The fonts are in [`fonts/`](fonts) and are served from there, not from Google. The first three
are under the SIL Open Font License, which is beside each. `fartlek-symbols.woff2` is ours. It
holds the symbols of the states, the tick and the spinner, because JetBrains Mono as Google
serves it lacks some of them.

## Space and shape

- **A lane is 8 px.** Space comes in `--space-1` to `--space-6`: 8, 16, 24, 40, 64 and 112 px.
- **Corners are 4 px** (`--radius`), and **one corner bends** (`--bend`, 40 px): the top left,
  as in the mark. It belongs to the terminal picture and to the favicon. If everything bends,
  nothing does.
- No shadows and no gradients. Things stand apart by colour or by a line. Only the scenes have
  light and shadow, because they have depth.
- **Large pieces of track** may leave the edge of a pink field, in spruce, with the white line
  across them. One in a picture, cut from the mark and never redrawn.

## Motion

Only work in progress moves, as in the terminal (TUI-12). A spinner may turn and a clock may
count. Pages do not slide, fade or bounce into place. Everything stands still for someone who
asked for less motion.

In a scene, work is what moves: a job on its way, a credential handed over, a machine that is
made and deleted. **It is an interval**, as in a fartlek: it starts when somebody gets to it, goes
for less than five seconds, slows down and rests. So it needs no button. For less motion it
stands still.

**Scrolling belongs to the reader.** Nothing is pinned to the window but a list of
contents, nothing snaps into place, and no scene moves with the scrollbar. The list is a lane, and
the part that the reader is in wears the bib.

## Pictures

The product is the picture. Show the terminal as text that can be selected, not as a
screenshot, with names that are plainly made up, such as `acme/ios-app`. It is always dark, on
any page. Show runners that need somebody too: a screen where all is well sells nothing.

The program can also be shown alive, in an `ft-window`: the window of a terminal app, in the colours
such an app comes with (`data-theme="window"`), because there the brand stops. It is as wide as
the program needs, 60 columns, so on a phone its letters are smaller than any others. It belongs to
whoever taps it, and `q` stops it.

No stock photographs, and no illustrations of clouds, rockets or servers.

### The scenes

Each section of the site's front page has a scene: a part of one small world, seen from above, as
a model on a table.

- **Solid, matt and rounded.** Simple bodies in the brand's colours, one sun, soft shadows. No
  textures, no gloss, no glow. Glass is only for a wall that can be seen through.
- **The ground is the page.** It has the colour of the section's theme and no edge, so the words
  and the scene stand on the same thing.
- **The track is the line.** Jobs run in lanes, spruce with a white line across, that lie side
  by side and bend together.
- **A job is a bib**, a small rounded block, pink or birch on a spruce lane, and pink elsewhere.
- **The forest is spruce.** It stands round the track, and never behind words.
- **A boundary is a wall.** What cannot pass bounces off it. What it cannot reach stands behind
  it, with `✗` and its name. What can pass has a way out that is seen.
- **Places have names**, the ones in the README: your Mac, the daemon, `ci`. Names are text, never
  smaller than `--text-small`, also on a phone.
- **States** keep their colour, and their symbol and word wherever one is named. Amber still
  means that a person is needed.
- **One thing each.** A scene that needs a legend is two scenes.
- **Good when it stops.** The picture that it ends on is complete, and says it all.

## Voice

Fartlek talks like a good training partner: brief, calm, and honest about the hill ahead.

- **Say what it does, then stop.** Short sentences and plain words. British spelling.
- **Be exact.** "Runs four jobs at once on one Mac" and not "scales effortlessly". Claim
  nothing that has not been seen to work.
- **Say the hard part.** If it needs an administrator's password, say so before the command.
- **When something fails**: what failed, why, and what to do next, naming the command.
- **One running joke is enough** on a page, and none in an error message.

| Say | Not |
|---|---|
| Jobs don't run as you. | Enterprise-grade isolation for modern teams |
| Runners wait when the disk is unplugged, and carry on when it is back. | Seamless, resilient storage |
| `mac-app` needs a desktop session. Sign in as `desktop`. | Oops! Something went wrong |

Lines to use:

- **Headline:** Stop renting Macs. The line below it says what Fartlek does, because the headline does
  not: GitHub Actions, on a Mac you own, for macOS and Linux jobs.
- **In a sentence:** Fartlek turns a Mac you own into your GitHub Actions CI, for macOS jobs and
  Linux jobs. Runners pick themselves up after a crash or a restart.
- **About the name:** Fartlek is Swedish for speed play.

"GitHub", "GitHub Actions" and "Mac" are other companies' names. Use them to say what Fartlek
works with. Never use their logos, or anything that looks as if they made it.

## Building with it

Load [`tokens.css`](tokens.css) and then [`components.css`](components.css). The site has no
colours or sizes of its own. If something is missing, it is added here first.

```html
<a class="ft-button" href="#install">Install Fartlek</a>
<a class="ft-button ft-button-second" href="…">Read the source</a>
<a class="ft-link" href="…">How accounts work</a>

<div class="ft-command">
  <code>brew install punkstar/tap/fartlek</code>
  <button type="button">Copy</button>
</div>

<pre class="ft-terminal" data-theme="dark" tabindex="0"
  ><span class="ft-busy">◆ busy</span>     ios-app-1   build-and-test / ios   12m</pre>
```

The window of a terminal app is an `ft-window` with an `ft-window-bar` and an `ft-terminal` in it.

- One `ft-button` for each screenful. The rest are `ft-button-second` or links.
- "Copy" says "Copied" for two seconds after it worked. The words around it do not move.
- Light and dark follow the reader's system. `data-theme` on an element fixes one for what is
  inside it.
