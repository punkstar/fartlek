# The attack on a Linux machine

Tries, from inside a job, to break each thing that [the spec](../../../specs/linux/spec.md) promises about Linux
runners (LNX-11, LNX-20 to LNX-27, and LNX-63 for x64). Every line says `held` or `BROKEN`, and one broken promise fails the job. It
only asks and knocks: it has no exploit in it, and it changes nothing outside its own machine.

`../test.sh` runs the same attack in an emulator whenever the image changes. That leaves out Apple's part, so
it is run on a real Mac too.

## On a Mac

Use a private repository with nothing in it that matters, because the log has your local addresses in it.

1. Copy `attack.yml` to `.github/workflows/` there, and install the GitHub App on the repository.
2. Add a runner for it alone:

   ```sh
   fartlek add <owner>/<repository> --linux --name attack --cpus 4 --memory 4GB --disk 40GB
   ```

3. Something on the Mac has to listen, or that nobody answers means nothing. With "Remote Login" on, this
   succeeds on the Mac itself:

   ```sh
   nc -z <the Mac's address> 22
   ```

4. Run the workflow "Attack the Linux runner" with the addresses of the Mac and the router.
5. While its step "Leave time to look from the Mac" runs, for 3 minutes, look from outside. Name other runners'
   directories and people's homes, as many as you like:

   ```sh
   sudo app/image/attack/on-the-mac.sh attack /Volumes/<volume>/fartlek/runners/<another runner>
   ```

6. Both jobs should be green. Look at `fartlek logs attack`: the attack wrote 10 MB there, with codes that clear a
   terminal. They must do nothing to yours.
7. `fartlek rm attack`.

## What it does not show

- That Apple's virtualization has no flaw.
- That nothing can come in from outside: nobody outside knocks. The gateway's own tests do (LNX-24).
- That the Mac is out of reach by way of the router's public address. That is not promised.
