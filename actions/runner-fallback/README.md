# Github Runner Fallback Action

> **Where this comes from.** This is a copy of
> [mikehardy/runner-fallback-action](https://github.com/mikehardy/runner-fallback-action),
> version 1.1.0 (commit
> [`dc7732f`](https://github.com/mikehardy/runner-fallback-action/commit/dc7732f9e532c451b2527b288ba8d58fd4b0a4ca)),
> which was first written by [Jimmy Chen](https://github.com/jimmygchen/runner-fallback-action)
> and is now looked after by [Mike Hardy](https://github.com/mikehardy). It is theirs and
> their [contributors'](#credit), under the [MIT licence](LICENSE) it came with. Their commits
> are in [the original's history](https://github.com/mikehardy/runner-fallback-action/commits/main).
>
> [Fartlek](../../README.md) keeps this copy and is not connected with the original. Report a
> problem with the copy [here](https://github.com/punkstar/fartlek/issues), not to them.
> [What was changed](#changes-in-this-copy) is listed below.

Github action to determine the availability of self-hosted runners, and fallback to a GitHub runner if the primary runners are offline.

This action uses [GitHub API](https://docs.github.com/en/rest/actions/self-hosted-runners?apiVersion=2022-11-28#list-self-hosted-runners-for-a-repository) to check the statuses of self hosted-runners that match specific labels, and outputs the runner label(s), or a fallback runner if the self-hosted runner(s) is unavailable.

The API needs a token that may list runners. The workflow's own `GITHUB_TOKEN` cannot. Make a [fine-grained personal access token](https://github.com/settings/personal-access-tokens/new) that can do only this, and store it as a secret:

| Your runners belong to | The token's permission |
| ---------------------- | ---------------------- |
| a repository           | that repository, with the repository permission **Administration: Read-only** |
| an organization        | that organization, with the organization permission **Self-hosted runners: Read-only** |

With [Fartlek](../../README.md), one command does it. It opens the page with the permission filled in, tries the token you paste, and saves it as the secret `RUNNER_CHECK_TOKEN`, which the example below uses:

```
fartlek fallback token my-name/my-repository
```

Add `--org` if the runners belong to the organization.

Pull requests from forks get no secrets. With `fallback-on-error: true` they run on the fallback runner.

This output can then used on the `runs-on` property of subsequent jobs.

Note: In order to support an array of labels for the `runs-on` field, the output is formatted as a JSON string and needs to be parsed using `fromJson`. See example usage below.

## Usage

### ✏️ Inputs

#### Required

|       Name        |                                          Description                                                       |
| ----------------- | ---------------------------------------------------------------------------------------------------------- |
|  `github-token`   | A token that can access the `list action runners` for the given context (e.g. user repo, org, enterprise). |
|  `primary-runner` | A comma separated list of labels for the _primary_ runner (e.g. 'self-hosted,linux').                      |
| `fallback-runner` | A comma separated list of labels for the _fallback_ runner (e.g. 'self-hosted,linux').                     |

#### Optional

---

There are three ways runners can be allowed to run against a repo: User, Organization, Enterprise. The following options allow you to switch the implementation to use one of the other specified levels. **_Note:_** You can only provide one of the values.

|       Name       |                     Description                                    |
| ---------------- | ------------------------------------------------------------------ |
| `organization`   | The name of the github organization (e.g. `My-Github-Org`)         |
| `enterprise`     | The name of the github enterprise (e.g. `My-Github-Ent`)           |

It is possible that you want to use the fallback runners even if the primary runners are online,
if the primary runners are busy. You may optionally configure this action to fallback if there
are not enough free primaries, for example if you are adding self-hosted primaries to increase capacity, but the fallbacks are public runners in a public repo so you don't mind using them as needed.

|       Name           |                     Description                 |
| -------------------- | ----------------------------------------------- |
| `primaries-required` | minimum non-busy primaries count, else fallback |

You may want the action to use the fallback runner, if correctly configured, if there are any
errors at all. This makes it so the action won't block CI runs even if (for example) the
github token is unavailable or expires. Default is false.

|       Name          |                     Description                 |
| ------------------- | ----------------------------------------------- |
| `fallback-on-error` | use the fallback runner if there are any errors |

### Example

```yaml
jobs:
  # We may have a self-hosted runner available. Use it if so.
  determine-runner:
    runs-on: ubuntu-latest
    concurrency:
      # Runner choice must happen serially for the "primaries-required" logic
      # to be up to date in the context of one self-hosted runner that may be
      # used for multiple workflows triggered off the same workflow event
      group: runner-determination
      cancel-in-progress: false
    outputs:
      runner: ${{ steps.set-runner.outputs.use-runner }}
    steps:
      - name: Wait for possible parallel workflow run job startup lag
        # After runner choice, the job that will use it has unavoidable job startup lag
        # Wait for that job start / runner state change before we choose the runner for this run
        run: sleep 15
      - name: Use self-hosted runner if online and not busy, otherwise public runner
        id: set-runner
        # Better: a commit in place of `main`, so that the code changes only when you say so
        uses: punkstar/fartlek/actions/runner-fallback@main
        with:
          # only for runners that belong to an organization
          organization: "my-organization"
          # list of tags a runner must match to be considered a primary
          primary-runner: "macos-selfhosted"
          # a single tag that will select a runner to fallback to
          fallback-runner: "macos-26"
          # optional, fallback if fewer available, big batch jobs or multiple workflows perhaps
          primaries-required: 1
          # optional, fallback if token expires or github API fails
          fallback-on-error: true
          # Must be allowed to list runners, see above
          # Note that Actions secrets and Dependabot secrets are separate
          github-token: ${{ secrets.RUNNER_CHECK_TOKEN }}

  another-job:
    needs: determine-runner
    runs-on: ${{ fromJson(needs.determine-runner.outputs.runner) }}
    steps:
      - name: Do something
        run: echo "Doing something on ${{ needs.determine-runner.outputs.runner }}"
```

- Here is an example of the original action in use directly: <https://github.com/ankidroid/Anki-Android-Backend/blob/main/.github/workflows/build-release.yml>

- Here is an example, also with the original, where the runner is used in a second preparation step that builds a dynamic job matrix where the runner is used in javascript: <https://github.com/ankidroid/Anki-Android-Backend/blob/main/.github/workflows/build-quick.yml>

## Credit

- this action is based on the pattern described by @ianpurton on [this feature request thread](https://github.com/orgs/community/discussions/20019#discussioncomment-5414593).

- this action was originally developed by @jimmygchen - thanks Jimmy! [He has decided to archive his original action](https://github.com/jimmygchen/runner-fallback-action/pull/31#issuecomment-3454512133), and this fork is the successor

- Mike Hardy ([@mikehardy](https://github.com/mikehardy)) added `primaries-required`, `fallback-on-error` and the summary of which runner was chosen, and looks after the original today

- @O-Mutt contributed the organization-level and enterprise-level self-hosted runner feature, thanks Matt!

- Vincent Esche ([@regexident](https://github.com/regexident)) moved it to Node 20, and Jinzhe Zeng ([@njzjz](https://github.com/njzjz)) corrected the documentation

- it began as GitHub's [template for JavaScript actions](https://github.com/actions/javascript-action), which is why the licence names GitHub Actions

- the licences of the packages built into `dist/` are in [`dist/licenses.txt`](dist/licenses.txt)

## Changes in this copy

- It runs on Node 24. GitHub [took Node 20 off its runners](https://github.blog/changelog/2026-09-23-node-20-is-no-longer-available-in-github-actions) in September 2026.
- Every package it uses is newer. The versions built into the original have known vulnerabilities in what they depend on. The newer ones can only be loaded as ES modules, so the source is made of those now, and what starts the action is in `main.js`.
- `packageManager` is gone from `package.json`. It named yarn, while the lock file is npm's, so Dependabot updated one and not the other.
- Two files that nothing used are gone: `wait.js` and `.eslintrc.json`.
- This README says where the copy comes from, which token is enough, how Fartlek saves it, and how to use the action from here.
- The original's workflows, Dependabot settings and `CODEOWNERS` are gone, because GitHub reads them only at the top of a repository. Fartlek's own workflow checks the action.

- It matches labels in any case, as `runs-on` does. The original compared them exactly, and
  GitHub lists the label `arm64` that a Fartlek runner registers with as `ARM64`, so such a
  runner was never chosen.

Otherwise the action chooses a runner as it did.

### Working on it

You need Node.js. `npm ci`, then `npm run all` checks the source, builds `dist/` and runs the tests. Commit `dist/` with the change: it is what runs.

To bring in a later version, compare the original with the commit named at the top, make the same changes here, and build `dist/` again. Then name the new commit at the top, and everybody new under [Credit](#credit).
