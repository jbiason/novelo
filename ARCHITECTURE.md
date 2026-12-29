# Architecture

This document describes how Novelo is put together: what each part does, where
it lives, and the decisions that aren't obvious from reading a single file. It
names modules and concepts rather than functions or lines, so it only needs
changing when the structure or a decision changes. For how to run and test
Novelo, see [README.md](README.md).

## Overview

Novelo is a single-user application for short notes, written like a microblog.
A note has a title and up to 500 characters. You continue a thought by adding
a *followup* to a note. Any note can have several, so notes grow into trees.

- A **note** is one Markdown file.
- A **top-level note** follows no other. The timeline lists only these.
- A **thread** is a top-level note and everything below it.
- A **branch** is any note and everything below it.
- A thread is **public** or private as a whole. The **owner** sees everything,
  and a **visitor** sees only public threads.

The files are the only data. There is no database and no index on disk.

## Workspace

- `core/` (`novelo-core`): note files, threads, visibility, search and changes.
  It has no web, async or interface dependencies.
- `web/` (`novelo-web`): the web interface, which is the `novelo` program.

**If two interfaces would need the same rule, it goes in the core.** Another
interface, such as a desktop one, should be possible without moving code out of
`web`. So the core validates lengths, tags and dates, decides what a visitor may
see and detects conflicts. An interface asks for confirmation, shows messages
and turns Markdown into HTML.

## The note files

`Bikes/Test ride.md`:

```
---
date: 2026-12-26T09:12:05
parent: "[[Bikes/Looking for one]]"
tags:
  - motorbike
---
Test ride done. Too heavy in the city, great on the road.
```

| Property | Meaning |
|---|---|
| `date` | When the note was created, in local time. Editing never changes it. |
| `parent` | The note that this one follows. Top-level notes don't have it. |
| `tags` | Optional, with Obsidian's rules for what a tag can be. |
| `public` | `true` makes the thread public. Only matters on a top-level note. |

- **The path is the title and the ID.** `Thoughts/Titles in Notes` is the file
  `Titles in Notes.md` in the folder `Thoughts`, which is created if it doesn't
  exist. So there can't be two notes with the same title in a folder, and a title
  can't have what some system doesn't allow in filenames, such as `?` or `:`, nor
  `#`, which can't be in an Obsidian link.
  Files added by hand can have any name, and keep it until their title is changed.
- **Followups are in the folder of their parent**, so their titles can't have `/`.
  Moving a note to another folder also moves the followups next to it, and theirs.
  Those that were put elsewhere by hand stay there.
- **Another title is another ID.** The `parent` of the followups is updated, but
  not links in the text, and the note's old address stops working.
- **Older notes have no title.** They are named after their date, such as
  `2026-12-25T14-30-22-481093`. They are shown without a title until they get one.
- **Dates have whole seconds**, as in Obsidian. A note made in the same second as
  another gets the next one, so that they stay in order.
- **`parent` is an Obsidian link.** Obsidian also reads links in properties, so
  its graph and backlinks connect the notes without a link in the text.
- **Only `parent` is stored.** Followups are found from it, so the two sides of
  a link can't disagree. A link in the text never affects a thread.
- **What Novelo doesn't know stays.** Other properties and their order are kept,
  and the properties are only written again if one of them changes.
- **URLs don't count** towards the 500 characters, and neither does the title. A
  character is what a person would call one, so an emoji counts once.
- **Hidden files and folders, links to folders and anything that isn't `.md`** are
  ignored, so the notes folder can also be an Obsidian vault. Novelo keeps two
  folders of its own in it: `.trash/`, with deleted notes, and `.novelo/`, with
  the lock, the journal and files still being written.

### Files that don't follow the rules

Reading never fails because of a file, and never fixes one. The note is shown as
well as possible and listed as a *problem*. When in doubt, it is private.

| Situation | Result |
|---|---|
| The file can't be read | It is only listed as a problem. |
| No valid `date` | Dated by the filename, if it is a timestamp, or else by the modification time. Private if top-level; a followup stays in its thread. |
| Properties that can't be parsed | A private, top-level note with the whole file as its text. Novelo never rewrites it, so it can't be edited. |
| `parent` doesn't exist | Top-level and private, even with `public: true`. |
| Parents in a loop | The oldest note of the loop is top-level, and the thread is private. |
| An invalid tag | Only the tag is ignored. It stays in the file. |

## The core

### Code map

- `library`: all the notes in memory, connected into threads, and every read.
- `write`: every change, as more operations of the library.
- `store`: the folder on disk: the lock, safe writes, the trash and the journal.
- `note`: a single note: its ID, its version, and turning a file into a note and
  changes into a file.
- `title`: which titles can name a file, and the ID that they give.
- `length`: counting characters.
- `search`: finding words in titles and texts, ignoring case and accents.
- `problem`: what can be wrong with a file.

### Reading

Opening a library reads every file, with several threads, and then connects each
note to its parent, so the order of the files doesn't matter. After a change,
all the threads are connected again from the notes in memory. That is simpler
than updating them in place, and fast enough: with 10,000 notes, opening takes
about 0.2 s and a change under 20 ms (`core/examples/measure.rs`).

- **Every read says who is asking**, a `Reader`, and only returns what they may
  see. An interface can't leak a note by forgetting to check. For a visitor, a
  private note is the same as one that doesn't exist. Changes don't take a
  reader, so an interface has to know that it is talking to the owner.
- **Files are only read at startup.** Changes made elsewhere show after starting
  again, or when they get in the way of a change (see below).
- **Nothing walks a thread recursively**, as it can be of any depth.

### Changing

- **Conflicts:** each note has a `Version`, a fingerprint of its file. An
  interface gives back the version it showed, and the change is refused if the
  file is different by then. The library then has the current one, to show next
  to what the user wrote.
- **Safe writes:** a file is written under a temporary name and renamed into
  place, so there is never half a note. A note never replaces another file; if
  the title is taken, it is refused.
- **The journal:** a deletion or a new title can change several files. Its steps
  are recorded in `.novelo/journal` first, and an interrupted one is finished
  before the next change or when the folder is opened. The steps say what to do
  and not what to write, and do nothing if already done, so they can be
  repeated, and notes edited in between are safe.
- **A new title** is checked first, together with everything that has to move.
  Then the text and tags are saved, and only then are files renamed, so what was
  written is never lost.
- **Deleting** is either the whole branch, or only the note, with its followups
  moving to its parent. Without a parent, they become threads with the same
  visibility. The trash has no folders. The ones that become empty stay.
- **One process per folder**, with a lock that the system releases if Novelo
  crashes.

## The web interface

Axum serves it, Maud writes the HTML and htmx updates parts of the page.

### Code map

- `main`: startup. Loads the settings, opens the library and listens.
- `config`: the settings, from the command line, the environment, the
  configuration file or the defaults, in that order.
- `guard`: what every request and response goes through (see
  [Security](#security)).
- `app`: what each address does. The library is behind a single lock, shared by
  reads and held alone by changes.
- `views`: the HTML of every page.
- `map`: where each box of the map goes.
- `markdown`: notes as HTML. It comes from Loom.
- `assets`: the CSS and JavaScript, which are part of the binary.
- `assets/app.js`: conveniences, such as the character counter, going from the
  title to the text with Enter, clicking anywhere on a card and warning about
  unsaved text.
- `assets/length.js`: the core's character count again, for the counter.

### Pages and htmx

- **Everything works without scripts.** Links and forms are ordinary ones, with
  addresses that can be opened on their own. After a change, the browser is
  redirected to the result.
- **An htmx request gets a single area**: the thread, the whole content of the
  page if the list of threads changes, or the next threads when loading older
  ones. `app` decides which, and can redirect the answer with `HX-Retarget`,
  because an error may need another area than the one the form expected.
- **There are no out-of-band updates.** Threads are small, so drawing a whole
  one again is cheap, and no action has to know what else is on the page.
- **The server keeps no state of the page.** What is open (a form, a
  confirmation, the map) is in the address of the request.
- **Errors are areas too.** A refused change answers with the same form, what
  was written and the reason, and the right status code. htmx is set to show
  every answer except the guard's refusals.
- **A refused change doesn't lose what was written.** If the note was deleted
  elsewhere, the text goes to the form for a new note.

### The map

A thread can also be seen as boxes that grow down from the top-level note. The
server draws it as SVG, and the links in the boxes are ordinary ones. The
selected note is in full next to it, drawn by the same code as in the list.
Actions have `?view=map` in their address, so that their result is also the map.

Each note without followups has a column, and the others are centered over their
followups. A long thread is a narrow column, but many branches make it wide.

### Security

There is no login yet, so **whoever can make a request is the owner**. Until
there is one:

- `config` only accepts addresses of this machine to listen on.
- `guard` refuses requests for any other host name, which stops sites that point
  their own name here, and requests forwarded by a proxy, which would let
  everyone in.
- `guard` refuses changes that don't come from Novelo's own pages.

These always apply:

- HTML in a note is shown as text, links only have safe schemes, and images are
  links, so a note can't run or load anything.
- The Content-Security-Policy only allows Novelo's own files. There can't be any
  inline scripts or styles, including htmx's `hx-on`. This is why the map uses
  SVG attributes for its positions.
- Pages are never stored in the browser's cache, nor in htmx's history.

## Tests

- **Core:** next to the code, and in `core/tests/` for whole folders. Random
  sequences of changes have to give the same threads as reading the folder
  again, and deletions and renames are interrupted after each step.
- **Web:** `web/src/tests.rs` makes requests to the router, without a network.
- **Browser:** `web/tests/browser.py` uses the program in Firefox, for what
  needs scripts. It only needs Python and Firefox, and `cargo test` doesn't run
  it.
- `core/tests/lengths.json` has the examples for counting characters. Both the
  core and the browser test use it, so the two counts can't drift apart.

## Decisions

- **Titles.** At first notes had none, as it is one more thing to think of, but
  then a list of files only showed timestamps. The title is only in the filename,
  not in a property, so the two can't disagree.
- **No index file.** Reading everything is fast enough, and an index could
  disagree with the files. If it ever becomes slow, a cache has to be safe to
  delete.
- **No separate public index.** Visitors read the same notes through a filter,
  so there is nothing to keep in step.
- **Axum and Maud instead of TopCoat,** which Loom uses. There, combining it
  with htmx worked but made the code much more complex.
- **htmx is on trial.** The server only sends ordinary HTML for one area, so a
  small script could replace it without changing much more than a few headers.
- **The map is vertical for now,** to be reviewed after using it. Only `map`
  would have to change, as `views` just draws what it says.

## Not done yet

- **Hosting:** an account (`novelo account`, with the password hashed with
  Argon2id and kept outside the notes folder), logging in, and what visitors
  see. The core is ready for visitors, but `web` always reads as the owner, so
  every `Reader::Owner` there has to become whoever is asking. Without an
  account, the limits in [Security](#security) stay. With one, logging in is
  needed on this machine too.
- **Release:** packaging, and the file format in the README.

Images and noticing changes to files while running were left out of the first
version on purpose.
