# Recordings of the real runner

**There are none yet.** Everything in `../made-from-source` was put together from the format
strings in the source of GitHub's runner (`actions/runner`, commit `55f52e5`), because no real
runner has run under Fartlek so far.

After the first real one has run a few jobs (checkpoint C-1), add what it printed here:

1. `fartlek logs <name> > <what-happened>.txt`. Read the file and take out what is private, such
   as the names of repositories.
2. Run `cargo test -p fartlek-core run_80`. It fails, and prints what Fartlek understood. If that
   is right, put it beside the recording as `<what-happened>.expected`.
