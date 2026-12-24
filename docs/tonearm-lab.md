# Tonearm Lab

What developers do to songs for everyone, on one page (Windows, `src/lab.rs`, in
the sidebar under Developer): mixes put right by ear, and work the computer does
by itself. The engine for that is `lab` in the core, which knows nothing of the
page.

## Mix studio

Two places for songs (`src/studio.rs`). A click on one picks its song, from the
most played or a search, and with both there Edit transition opens on them with
Save & Verify as its main button. Once the mix is verified the places empty for
the next pair.

## The kinds of work

| Work | What it makes | Where it goes | Needs |
|---|---|---|---|
| Enhanced vocals (`lab/vocals.rs`) | a better voice map | `voice-maps.md` | a graphics card with 6 GB |
| Beats and keys (`lab/beats.rs`) | tempo, key and beat lines | `community-analysis.md` | nothing |

Beats and keys lists the songs played most on this account that nobody has
fully analysed. Phones then take those analyses in place of their own, rougher
ones.

A new kind of work is a `Work`, a `make` that does it for one song, and a list
on the page. The engine gives it the rest.

## A batch

- A batch is a list of tasks, each a kind of work on one song, done one at a
  time: only one batch runs at once, the test included.
- Before each heavy step a task calls `Job::wait`, which holds it while a game or
  another app has the whole screen, even minimised, and for work that started by
  itself while someone uses the computer.
- **Stop** shows at once. What the computer is in the middle of (a few seconds of
  music, or one analysis) ends a moment later, and a new start waits for that.
- A song that fails is passed over. A failure the next song would have too (no
  network, no graphics card) ends the batch.
- The ticks are kept, so a batch stopped halfway goes on from the song it was on.
- The time left goes by what each kind of work takes (`Work::takes`), as an
  analysis takes about 10 seconds and a voice map about a minute.

## Asked for by name

**Enhance vocals** in a song's menu, or Enhance on the Vocals card, has that
song's voice map made before anything else. Songs asked for are done in the order
they came, and the batch they interrupted then goes on with what it had left.
Stop ends it all.

The phone's menu has it too, as does a computer without the graphics card: the
account's hub (`tonearm-connect.md`) hands the song to one of the account's
computers that make voice maps, whichever has the least to do, whatever is
playing where. With none online it keeps the song until one opens Tonearm, 20
songs at most. A computer that goes offline halfway has its songs handed on. Who
asked is told once it is done, or why it can't be, if they are still online.

Only developers have it, as with the rest of the page.

## Work while I'm away

Off at first. Every ten minutes that Tonearm is open and nobody has used the
computer for five, it starts on the songs used by listeners, all of Beats and
keys, and the ticked songs. It ends when someone is back, who can go on with the rest (Continue), and skips a song that
failed until the app is opened again. A computer without the graphics card for
voice maps leaves those out. A batch keeps the computer awake, but a sleeping one
isn't woken.

Several computers can do that without knowing of each other. Each looks in its
own two minutes of every ten and takes the songs in its own order, both worked
out from its device id, and asks before each song whether it is done by now. Two
can still do the same one, which only costs the time: the server keeps the
first. With many computers the server should hand the songs out instead.
