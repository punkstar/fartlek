# The website

[fartlek.nickjones.app](https://fartlek.nickjones.app), a Cloudflare Worker that serves
files. [The spec](../specs/site/spec.md) says what it does, and
[the brand's guide](../brand/README.md) how it looks and sounds.

| Path | What it holds |
|---|---|
| `pages/` | The pages, and where things go on them. Copied as they are |
| `scene/` | The 3D scenes of the front page, drawn with [three.js](https://threejs.org). `main.js` has the camera and plays them, `play.js` says for how long, and the other files are the scenes |
| `terminal/` | The living terminal. `program.js` is the terminal interface in small, without a browser, and `main.js` puts it on the page. When the real one changes in `app/crates/fartlek-tui`, change it too |
| `pages/scene/`, `pictures.js` | A picture of each scene, for browsers that cannot draw it. After a change to `scene/`, make them again with `npm run build && node pictures.js`, which needs Playwright |
| `pages/_headers` | What Cloudflare tells browsers, such as to load nothing from elsewhere but the script that counts visits |
| `build.js` | Puts `pages/`, what they need of `brand/`, and `scene/` and `terminal/` as a script each into `dist/`. It also draws the first picture of the terminal |
| `wrangler.jsonc` | The address, and how Cloudflare serves `dist/` |

## Work on it

You need Node.js 22.19 or newer.

```sh
npm install
npm run dev
```

The site is then at http://localhost:8787, and changes when a file does. `npm run check`
runs what a change has to pass. It needs no Cloudflare account, and publishes nothing.

A colour, a size or a font that is missing is added to `brand/` first. A command on the site
has to be in the [README](../README.md), word for word.

## How it is published

Cloudflare publishes what is on `main` (D-019). This is set up once, by somebody who can
administer both the repository and the Cloudflare account that has the domain
`nickjones.app`:

1. In [Cloudflare's dashboard](https://dash.cloudflare.com/?to=/:account/workers-and-pages),
   under Workers & Pages, create an application from a Git repository. Choose
   `punkstar/fartlek`.
2. Give it these settings:

   | Setting | Value |
   |---|---|
   | Name | `fartlek`, as in `wrangler.jsonc` |
   | Production branch | `main` |
   | Builds for other branches | On |
   | Root directory | `site` |
   | Build command | None. Deploying builds it |
   | Deploy command | `npx wrangler deploy` |
   | Deploy command for other branches | `npx wrangler preview` |
   | Build watch paths | `site/*` and `brand/*` |

3. Deploy. It makes the DNS record and the certificate for `fartlek.nickjones.app` itself.
   If it says that the domain has a DNS record already, delete that record and deploy again.

Connecting a Worker that is there already is under its Settings, then Builds. It publishes
nothing until the next push to `main` that changes a watched path.

**To see a change before it is merged**, open its pull request. Cloudflare builds the branch and
gives it a preview under `workers.dev`. The link is in Cloudflare's comment on the pull request,
and anybody who has it can open the preview. Search engines are told to leave it alone. A preview changes nothing at `fartlek.nickjones.app`.

**To see that a change was published**, look at its merge commit on GitHub. Cloudflare adds a
check there for each build, beside the ones from GitHub Actions. A commit that changed `site/`
or `brand/` and has no check from Cloudflare was not built: look under Settings, then Builds,
whether the repository is connected and the settings are the ones above.

When Cloudflare says that the project is disconnected from the Git account, look at
[the apps installed on GitHub](https://github.com/settings/installations). "Cloudflare Workers
and Pages" has to be there, with access to `punkstar/fartlek`. If it is, uninstall it there,
and connect the repository again from the Worker's Settings, which installs it anew.

To go back to an earlier version, revert the change on `main`. When that is too slow, choose
the version under Deployments in the dashboard, and revert the change afterwards.
