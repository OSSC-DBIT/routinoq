The OSSC router for the Arduino UNO Q. On the board:

```sh
curl -fsSL https://github.com/OSSC-DBIT/routinoq/releases/latest/download/install.sh | bash
```

It looks at the board, asks a few questions and switches it to a router on trial: without your `sudo routinoq keep` from a new login
the board goes back to its stock system. What you need and what to do when it stops:
[docs/install.md](https://github.com/OSSC-DBIT/routinoq/blob/main/docs/install.md).

How far the installer is tested: see the end of docs/install.md.
A board that is a router already only gets the newer programs; its settings stay. Changes:
[CHANGELOG.md](https://github.com/OSSC-DBIT/routinoq/blob/main/CHANGELOG.md).

`routinoq-aarch64.tar.gz` holds the programs, their units and example settings. The source is this repository at the tag of the release.
