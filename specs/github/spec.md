# GitHub

**Status:** draft for review · **Capability:** `github` · **API:** none (client side)

How Fartlek signs in to GitHub, which calls it makes, and how it explains GitHub's
refusals. All of this happens in the CLI and the TUI, as the person using them. The
daemon holds no GitHub credential (D-007).

## Signing in

- **GH-1** Fartlek finds a token in this order and uses the first it finds:
  1. the `FARTLEK_GITHUB_TOKEN` environment variable;
  2. the `GH_TOKEN` environment variable, then `GITHUB_TOKEN`;
  3. a token saved by `fartlek auth login`;
  4. the `gh` tool, if it is installed and signed in (`gh auth token`).
- **GH-2** Fartlek never requires the `gh` tool. Without it, sources 1 to 3 work.
- **GH-8** A token that GitHub rejects is reported, with the source it came from. The
  next source is not tried in its place.
- **GH-9** Talking to a simulated daemon, the client uses none of these sources. It sends
  a fixed pretend token to the fake GitHub and never looks for the person's own.
  `fartlek auth login` and `logout` refuse there: nothing real would be signed in to.
- **GH-3** `fartlek auth login --with-token` reads a token from standard input, checks it
  with GitHub, and saves it in the operating system's keychain for the current user. It
  is never saved in a plain file on macOS. On Linux, where there may be no keychain, it
  is saved in a file only the user can read, and the command says so.
- **GH-4** `fartlek auth status` shows who the token belongs to, where the token came
  from (never the token), and for each target of an existing runner whether the token can
  manage runners there.
- **GH-5** `fartlek auth logout` deletes the saved token and nothing else.
- **GH-6** With no token, a command that needs GitHub stops with exit code 4 and one
  line saying how to sign in. It never prompts for a token in the middle of another
  command.
- **GH-7** A token is never printed, logged or put in an error message, by any part of
  Fartlek.

Signing in through the browser with a device code comes after the MVP. It needs an OAuth
app registered for Fartlek, which is a step only Nick can take.

## Targets

- **GH-10** A target is a repository, written `owner/name`, or an organisation, written
  as its name. `fartlek add` takes either. A bare name is an organisation; `--org` and
  `--repo` say so explicitly when a script should not rely on the form. Neither takes a
  value. Listings mark an organisation's runners with `(org)`.
- **GH-11** Before registering a runner, the client checks that the target exists and
  that the token can manage its runners, and stops with a precise message if not.
- **GH-12** Targets are on github.com. The model carries a host so that other hosts can
  be added later without changing the store or the API.

A personal account has no account-wide runners: each of its repositories needs its own.
An organisation can have runners that all its repositories share. Fartlek supports both
and says which is which in its listings.

## Calls

Fartlek makes these calls and no others. Paths are for repositories; organisations use
`/orgs/{org}` in place of `/repos/{owner}/{repo}`.

| Purpose | Call |
|---|---|
| Who am I | `GET /user` |
| Does the repository exist, can I administer it | `GET /repos/{owner}/{repo}` |
| Does the organisation exist | `GET /orgs/{org}` |
| Token to register a runner | `POST /repos/{owner}/{repo}/actions/runners/registration-token` |
| The runners GitHub knows, all of them or those with one name | `GET /repos/{owner}/{repo}/actions/runners`, with `name` |
| Replace a runner's custom labels | `PUT /repos/{owner}/{repo}/actions/runners/{id}/labels` |
| Forget a runner | `DELETE /repos/{owner}/{repo}/actions/runners/{id}` |
| Repositories and organisations to choose from | `GET /user/repos`, `GET /user/orgs` |
| The key that a repository's secrets are encrypted with | `GET /repos/{owner}/{repo}/actions/secrets/public-key` |
| Does the repository have the secret, and save it | `GET` and `PUT /repos/{owner}/{repo}/actions/secrets/RUNNER_CHECK_TOKEN` |
| Newest runner release (no token; the daemon also makes this call) | `GET /repos/actions/runner/releases/latest` |
| One runner release by its version, for a pinned runner (no token; the daemon makes this call) | `GET /repos/actions/runner/releases/tags/{tag}` |
| The package itself (no token; the daemon makes this call) | `https://github.com/actions/runner/releases/download/{tag}/{asset}`, which the daemon builds itself ([upstream.md](../runners/upstream.md)). GitHub may send the caller on to another host, which is safe because RUN-11 checks what arrives |
| The image of Linux machines and what says which is the newest (no token; the daemon makes this call) | `https://github.com/punkstar/fartlek/releases/download/linux-image/{asset}`. LNX-41 checks what arrives |

The key keeper makes these, for Linux runners ([linux](../linux/spec.md)). The first three carry a proof that it is
the GitHub App, and the others a token that the third gave (LNX-34).

| Purpose | Call |
|---|---|
| Does GitHub take the key, whose the App is, and is it installed anywhere | `GET /app` |
| Where the App is installed | `GET /repos/{owner}/{repo}/installation`, `GET /orgs/{org}/installation` |
| A token for one target and one permission | `POST /app/installations/{id}/access_tokens` |
| Is the repository public | `GET /repos/{owner}/{repo}` |
| The organisation's runner groups, and whether public repositories may use them | `GET /orgs/{org}/actions/runner-groups` |
| A registration for one job | `POST /repos/{owner}/{repo}/actions/runners/generate-jitconfig` |

`fartlek linux connect` makes these, without a token, to have an App made in the browser (LNX-36). It
makes the first of the key keeper's calls too, to check the key.

| Purpose | Call |
|---|---|
| Is the owner a person or an organisation | `GET /users/{owner}` |
| The App that GitHub has just made, and its key | `POST /app-manifests/{code}/conversions` |

- **GH-20** Every call sends the API version header and a `User-Agent` naming Fartlek
  and its version.
- **GH-21** Lists are followed to their last page.
- **GH-22** A call that fails for a reason that may pass (a network error, a 5xx, a rate
  limit) is tried again up to 3 times, waiting as long as GitHub asks. If GitHub asks
  for more than a minute, the call is not tried again. Anything else fails at once.
- **GH-23** A registration token is requested immediately before it is used and is used
  once. Fartlek asks GitHub for no other kind of token, except for Linux runners (LNX-34): a runner is
  removed with the "Forget a runner" call (RUN-95).
- **GH-24** The runners call returns each runner's labels. A registration is one of
  Fartlek's when its custom labels include the runner's mark (RUN-26, RUN-96).
- **GH-25** Forgetting a runner that GitHub no longer has counts as done. "Not found" in
  answer to that call is not enough to know, because GitHub says the same to a token
  that may not see the runner (GH-34). It counts as done once GitHub no longer lists the
  runner.

## The token of the fallback action

A workflow that uses the [fallback action](../../actions/runner-fallback/README.md) needs a token
that may list a repository's runners, as the secret `RUNNER_CHECK_TOKEN`. GitHub lets nobody make
such a token but a person in the browser. `fartlek fallback token` does all the rest.

- **GH-50** `fartlek fallback token <owner/name>…` saves one token as the Actions secret
  `RUNNER_CHECK_TOKEN` of each repository that is named. They all have the same owner, because a
  fine-grained token has one. It needs no daemon, and no runner on this machine.
- **GH-51** It opens GitHub's page for a new fine-grained token, with its name, its owner, the
  longest time GitHub allows with an end (366 days) and its one permission filled in. It says what is
  left to do there: choose the repositories, and press the button. The permission is
  “Administration” (read-only) of a repository. With `--org`, for runners that belong to the
  organisation, it is “Self-hosted runners” (read-only) of the organisation. With `--no-browser`,
  over SSH, where no browser can be opened and in simulation, it prints the address.
- **GH-52** The token is pasted at the terminal, which does not show it. With `--with-token` it is
  read from standard input, and no page is opened. Without either, the command stops with exit code 7.
- **GH-53** Before anything is saved, the token is tried: it has to list the runners of every
  repository that is named, or with `--org` those of the organisation. A token that is not
  fine-grained is refused: a classic one that may list runners may also change every repository of its
  owner, and whoever can change a workflow can use the secret. Fartlek never offers the person's own
  token.
- **GH-54** The token is encrypted with the repository's own key, as GitHub asks, before it is sent.
  It is kept nowhere on this machine.
- **GH-55** What can be refused is found out before the browser opens: whether the person may
  manage the repository's runners and its secrets, and whether it has the secret already. One that is
  there is replaced only after asking (CLI-20).
- **GH-56** When it is done it says for which repositories, and how a workflow uses the secret.

## Explaining refusals

GitHub refuses with little detail. Fartlek turns a refusal into what the person must do.

- **GH-30** When GitHub says the token lacks a permission, the message names the target,
  the permission that is missing, and how to get it. GitHub reports the permissions a
  call accepts in a response header; Fartlek uses it when it is present.
- **GH-31** For an organisation, the message says that managing its runners needs an
  organisation owner, and for a classic token the `admin:org` scope. When the token came
  from `gh`, it gives the command that adds the scope.
- **GH-32** For a repository, the message says that managing its runners needs
  administrator access to the repository.
- **GH-33** A refusal because single sign-on has not been authorised for the token says
  that, and gives the link GitHub returns.
- **GH-34** GitHub answers "not found" both when a target does not exist and when the
  token cannot see it. The message says both are possible.
- **GH-35** A command that stops because a target was not found ends with exit code 6.
  One that stops because GitHub does not accept the token, or because the token lacks a
  permission, ends with exit code 4. Every other failure at GitHub ends with exit code
  1: a rate limit, a request that GitHub calls invalid, a registration that GitHub's
  runner is refused.

## The fake GitHub

- **GH-40** `fartlek-github` includes a fake GitHub server that answers the calls above
  from memory. Simulation mode and the tests use it. It can be told to refuse, to be
  slow and to fail, so every rule above has a test.

## Out of scope for the MVP

- Signing in with a device code.
- GitHub Enterprise Server and other hosts.
- GitHub Apps, and anything that needs a credential at rest.
- Enterprise-level runners.

- Secrets for Dependabot, which are separate. Its workflows run on the fallback runner when the
  action has `fallback-on-error: true`.
- Making the token without the browser, which GitHub does not offer.

## To be checked

- That GitHub's page takes what GH-51 fills in, and that the token then does what the action needs.
  GitHub's documentation describes the page's address. The first real use will show.
- What GitHub says to a member of an organisation who is not an owner, and the name it
  gives the missing permission in its answer's header. GH-31's message was built from
  memory of both. A real organisation (H-4) will show.
- A runner group that does not exist is found out only when the runner registers.
  Checking before would need a call that this spec's table does not have.
- Whether GitHub refuses to forget a runner while it is running a job. Its documentation
  lists a "validation failed" answer (422) for the call and does not say when. Fartlek
  does not depend on the answer: a busy runner is stopped first (RUN-94), and any refusal
  is reported with nothing deleted. The first real removal, in C-1, records what GitHub
  does.
- The longest label GitHub accepts. The mark is 24 characters.
- The exact scopes and fine-grained permissions each call needs, against GitHub's current
  documentation, when GH-30 to GH-32 are written. At the time of planning: registration
  tokens last one hour; organisation calls need an owner and, for fine-grained tokens,
  the organisation permission "Self-hosted runners" with write access.
