Copyright (c) Donald Montaine. Licensed under CC BY-SA 4.0.

# Running WebMV in the cloud

WebMV runs the same on a rented server (a VPS, a cloud virtual machine) as on a machine under your desk: one Debian 13 (or Ubuntu 26.04) server,
`sudo wmv install DOMAIN`, done. This page is about the one thing that changes - **backups and the master key** - when your provider
also offers its own snapshots of the whole machine.

## A whole-machine snapshot

A provider's snapshot (or image backup) copies the server's disk at one moment. Restoring it is, for WebMV, the same as the power going
off at that moment and coming back: every transaction WebMV had committed is there, and none is half there (WebMV's commits are atomic,
and its crash test kills the server 200 times mid-write without losing or tearing one). So a snapshot is a good way to get the
**whole machine** back quickly.

What a snapshot holds that you may not expect is the **master key**. WebMV seals it with `systemd-creds`:

- **With no TPM** (many cloud machines have none: `systemd-analyze has-tpm2` answers `partial` or `no`), `systemd-creds` seals the key
  with a secret file on the same disk. The snapshot therefore holds the data **and** what opens it: it restores with no recovery kit,
  and it is exactly as sensitive as the live server. Anyone who can reach your provider account's snapshots can read every record.
- **With a virtual TPM**, the key is sealed to that TPM. Whether a restored snapshot still has the same TPM depends on the provider and
  on how you restore (into the same machine, a new one, another region). If it does not, WebMV cannot open its key, and you need the
  recovery kit (`sudo wmv key restore --recovery-key-stdin`). **Check your provider**, or better: restore one snapshot into a test
  machine once and see.

## Why WebMV's own backups still matter

A snapshot brings back the whole machine as it was. It cannot:

- put back **one** database, or one database **to 2 pm yesterday** - WebMV's backups and its transaction archive can
  (`wmv backup restore DB --to TIME`, see [Backups](backups.md#restoring-to-a-backup-or-to-a-moment));
- **prove** it can be restored - WebMV's weekly drill restores the newest backup into a scratch folder and compares it with the live
  database, every Sunday, and says so in `wmv backup status`;
- move you to **another provider** - WebMV's backups and the recovery kit bring an installation back on any Debian 13 or Ubuntu 26.04 machine
  (`sudo wmv install DOMAIN --restore DIR --recovery-key-stdin`).

Keep both: the snapshots for getting the machine back fast, WebMV's nightly backups for everything else. They are on as delivered.

## The same-provider trap

If the snapshots, the server and your off-site copies all live with **one provider and one account**, then losing that account - a
billing dispute, a stolen password, the provider's own failure - loses all of them at once. That is the cloud version of the
`same_disk` health entry WebMV shows when backups sit on the same disk as the data.

So point WebMV's off-site copies at storage with **another provider or another account**, mounted as a folder on the server (a cloud
drive, an encrypted remote, a network share):

```
sudo wmv backup offsite init FOLDER
sudo wmv settings set backup_offsite_folder FOLDER
```

From then on every verified backup is copied there in the same run, read back and compared, and `wmv backup status` shows each copy.
See [Off-site copies](backups.md#off-site-copies) - including what a mounted folder does **not** protect against.

## Where to keep the recovery kit

At the delivered kit level (`stick`) the kit may be kept on any storage off this machine - that same other-provider folder is a good
place, or an encrypted remote you already trust:

```
sudo wmv backup kit --out FILE
```

Whoever can read that storage and also holds the backups can read every backup, so choose it as carefully as the backups themselves.
For regulated data (patients, payments), raise the level and keep the kit on **paper**, away from every machine and every account:

```
sudo wmv settings set backup_kit_proof paper
```

The levels are explained in [How the kit must be proven kept](backups.md#how-the-kit-must-be-proven-kept-four-levels).

## In short

| You want | Use |
|---|---|
| the whole machine back, fast | the provider's snapshots |
| one database, or a moment in time | WebMV's backups (`wmv backup restore`) |
| to know a restore works | WebMV's weekly drill (`wmv backup status`) |
| to survive losing the provider account | off-site copies with another provider or account |
| to open the backups on a new machine | the recovery kit, kept off this machine (or on paper) |
