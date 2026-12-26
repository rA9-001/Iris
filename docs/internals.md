# Iris internals

How Iris is put together, and why. Most of this is the reasoning behind decisions that look
arbitrary from the outside: startup timing, what libvlc will and will not do, and how Windows
file associations actually work.

See the [README](../README.md) for what Iris is and how to run it.

## The shape of it

One native exe, written in Rust against the Windows API. No runtime, no UI framework. Iris itself
is about 700 KB of it; the other 26 MB are libvlc, packed.

| Thread | Does |
| --- | --- |
| Window | Everything you see and touch. Never calls libvlc, never waits for a disk |
| Engine | The only one that calls libvlc. Takes commands, posts window messages back |
| Graphics warm-up | Loads the graphics driver, then ends |
| Ticker | One message per screen refresh while something fades. Asleep otherwise |
| Workers | Listing a folder, saving a clip, copying a frame, the registry |

| File | Holds |
| --- | --- |
| `main.rs` | Entry point and command line |
| `engine.rs` | libvlc: loading it, the command loop, its events |
| `bundle.rs`, `tools/pack.rs` | Unpacking libvlc from the exe; putting it in |
| `instance.rs` | One window for all files |
| `associations.rs`, `registry.rs` | File types, defaults, *Open with* |
| `clip.rs`, `frame.rs` | Saving a clip; copying a frame |
| `folder.rs`, `media.rs` | The rest of the folder; the file types Iris knows |
| `gfx.rs`, `text.rs`, `icons.rs` | The rasteriser, text, and the icons as shapes |
| `loc.rs`, `settings.rs` | English and German; `settings.json` |
| `ui/player.rs` | The main window: opening, transport, clock, messages |
| `ui/draw.rs`, `ui/input.rs` | The controls, drawn and handled |
| `ui/trim.rs`, `ui/files.rs`, `ui/dialog.rs` | Trim mode; file dialogs and drops; Settings |
| `ui/layer.rs`, `ui/widgets.rs`, `ui/window.rs` | Building blocks for the above |

## Launch time

From the start of the process, medians, the same machine and moment for both. Version 1.0 was
written in C# on WPF.

| | 1.0 | now |
| --- | --- | --- |
| Window on screen, no file | 1193 ms | **67 ms** |
| Window on screen, with a file | 1251 ms | **82 ms** |
| First frame of a 1080p60 video | 1553 ms | **490 ms** |
| Memory of the start screen | 112 MB | **7 MB** |
| Processor while playing, of one core | 69 % | **9 %** |

The machine was about 40 % busy with other things, so an idle one is faster on both sides.

What gets it there:

- **A plugin cache.** libvlc has some 320 plugin DLLs and describes them to itself by loading
  every one, on every start. `plugins.dat` is a cache of those descriptions; the NuGet package
  ships none, but libvlc writes one when asked with `--reset-plugins-cache`. The build does that
  once (`Iris.exe --build-cache`), and with `--no-plugins-scan` libvlc then reads one file and
  loads only the plugins a video needs. That is 30 ms instead of a second, and on a first
  launch after a download, when a virus scanner looks at every DLL, instead of many seconds.
  Paths in it are relative and time stamps are not compared, so it can be packed on one computer
  and used on another. If the file is missing, Iris makes it.
- **The engine and the window start side by side.** Both take about as long.
- **The graphics driver is loaded from the first moment.** Creating a Direct3D device takes 300
  to 450 ms on an NVIDIA card, nearly all of it the driver loading itself, and libvlc only gets
  to it after opening and probing the file. A device made on a thread of its own at the very
  start means most of that is over by then. This is what the first frame waits for, and Iris
  cannot make it shorter. Without a file it starts when a file dialog opens or a drag arrives.
- **No GPU for the interface.** For the same reason: a window that needed a Direct3D device
  could not be up in 70 ms.
- **No text input framework.** The moment a window first gets the focus Windows loads its input
  method framework into the process, 30 ms. Iris has no text fields, so its window thread opts
  out with `ImmDisableIME`. File dialogs do have them, and run on their own thread.
- **DLLs on demand.** `shell32`, `ole32` and a few others are delay-loaded, and the parts of the
  interface that a launch does not show have no window until they are needed.

What is left is mostly Windows creating and showing a window. An empty one costs 30 ms.

`IRIS_TRACE=1` writes the phases of a launch to `%TEMP%\iris-trace-<pid>.log`.

### One file

Windows can only load a DLL from a file, so libvlc cannot run from inside the exe. The first start
unpacks it into `%LocalAppData%\Iris\libvlc-<id>`, on several threads and beside the window
appearing: half a second, and the first video shows after 0.8 seconds instead of 0.4. Every later
start finds the folder and never touches the packed copy, so the size of the exe costs nothing.
Measured against the same version with libvlc in a folder beside it, there is no difference.

- **The id is made from the content.** A new Iris with the same libvlc uses the same folder. One
  with another libvlc makes its own and deletes the old one.
- **The folder has another name until it is complete**, so a start that was cut short is not taken
  for a finished one. If a part of it goes missing later, it is unpacked again.
- **The packing is Windows' own** (LZMS, `cabinet.dll`), so there is no code for it in Iris.
- **The parts a player never uses are left out**: sending and recording streams, finding them on the
  network, web pages, visualisations. No decoder is among them.

A plain `cargo build` carries no libvlc and looks for it in `libvlc\win-x64` next to the exe.

### No flicker

The window is shown cloaked (`DWMWA_CLOAK`), sized, drawn completely and only then uncovered, so
it is never seen empty, white or changing size. The class brush is dark, which covers later
resizes.

libvlc builds its own windows inside the one it is given, and the bars beside a picture of
another shape belong to them. Their class brush would erase them white. Iris sets it to the dark
one the moment there is a picture, and only then shows the video window.

## Drawing

The controls are layered child windows over the video. Windows blends them, and fading one is a
single number. They are disabled, so all mouse input arrives at the main window and is handled in
one place. Hidden controls cost nothing: only the video is left, which lets Windows hand its
frames to the display without composing them.

Shapes are drawn on the processor from distance fields, text comes from DirectWrite as coverage.
A full redraw of the bar takes about 3 ms, and there are few of them:

- Changes set a flag and post one message. However many there are, it is drawn once.
- During playback only the timeline and the clock are drawn, when the bar grows by a pixel or a
  second passes. A timer is set for exactly that moment. In a long film that is once a second,
  and nothing at all once the controls are hidden.

**Text over the picture has a dark halo.** No colour is legible over every video. Anything new
that sits over the picture wants the same.

**A narrow window leaves things out** rather than letting them collide: the volume slider, then
the speed, then the ten second skips. The start screen does without the shortcuts, then the logo.
The folder arrows need 900 px.

## Things libvlc will not tell you

- **Volume and speed do not stick until the file is playing.** Set right after `play`, there is
  no audio output to apply a volume to, and libvlc silently keeps its own value. Both are sent
  when the first *playing* event arrives.
- **A damaged file is often no error.** libvlc opens it, finds no duration and goes straight to
  *ended*, just like a video that finished. An ending without a length is therefore a failure.
- **Events can be about the previous file.** Every file has a number, and every event carries the
  one it belongs to. `set_media` joins the old file's threads before the number changes.
- **Calling libvlc from one of its callbacks can deadlock.** They only post a message.
- **Seeks pile up while dragging.** Only the last of a run is carried out.
- **Snapshots only go to files.** The event names the file; a worker puts it on the clipboard and
  deletes it. The clipboard is shared and can be busy, so that is tried a few times.

### No reverse frame step

`.` steps one frame on. There is no `,`, on purpose. libvlc has no reverse step, and a seek is not
a substitute: it moves the position but does not reliably repaint a paused picture. Measured, the
picture changed on two of eight single-frame seeks while the clock advanced on every one. Doing it
properly means keeping decoded frames in memory, a real feature with a real cost.

## Making Windows open videos with Iris

Iris is portable, but it can register itself, from the first launch or from *Set Iris as your
default player*. It writes to `HKEY_CURRENT_USER` only: no admin rights, nothing for other users,
and *Remove Iris* takes every key back out. That gives an entry in **Open with** for all 24 types,
**Play with Iris** in the right-click menu, and a page in **Settings → Default apps**.

Since Windows 8 the default lives in a per-extension `UserChoice` key protected by an undocumented
hash. **Iris never writes one**, and never touches a type whose `UserChoice` names an installed
app: that is a decision you made. Most types are not actually decided, though. For those Iris

- removes a `UserChoice` that points at software no longer installed, as *Reset* in Settings does.
  Windows denies writing to that key, so it has to be deleted through its parent; opening it for
  writing fails silently
- writes its ProgId as the per-user class default
- puts itself at the head of the extension's *Open with* history, which Windows falls back on

For a type an installed app holds, the dialog names it and links to the page in Settings.

`Iris.exe --set-default` does all of this without a window and exits with the number of types Iris
ends up with; `--remove` undoes it and deletes the unpacked libvlc. On launch Iris compares the registered path with its own and
registers again if it was moved. Debug builds and runs with `IRIS_PROFILE` leave the registry alone.

On Windows 11 *Play with Iris* is under **Show more options**: it is a classic shell verb.

## One window

Double-clicking a second video starts a second process, because Windows does not know the first is
running. It finds the mutex taken, sends its path to the open window with `WM_COPYDATA` and is gone
25 ms after it started, before it has loaded anything. It also passes on the right to come to the
front, which only the process in the foreground can give away. If the running window does not
answer, the new process opens its own: a second window is better than a lost double-click.

A file passed at launch opens **maximised**. That is not a preference, so it does not overwrite the
size the window normally has.

### Fullscreen

A maximised window stays maximised: the frame goes and the rectangle grows over the taskbar in one
step. Dropping to normal size first would leave the desktop uncovered for a moment. The rectangle
and placement from before are kept and put back on the way out.

## The rest of the folder

The arrows beside the file name step through the media files in the same folder, in Explorer's own
order (`StrCmpLogicalW`, so `clip2` comes before `clip10`). They stop at the ends, disappear when
there is only one file, and rest while a clip is being trimmed, because changing file would throw
the range away. The folder is read on a worker, so a slow drive does not hold up playback.

## Cutting a clip

`T` turns the timeline into a range, ten seconds around the playhead, or everything for a video
under 25 seconds. Playback loops inside it, so what you watch is the clip you are about to save.

Clips are made by `Windows.Media.Editing`, the pipeline the built-in player trims with: hardware
accelerated, and nothing to ship. libvlc could copy a range without encoding, but a copy has to
begin at a keyframe. Asked for ten seconds, it gave between 10 and 16. `Precise` trimming lands on
the frame, encoded with the source's own resolution, frame rate and bitrate.

Windows reads more containers than it writes. A clip from an MKV, WebM, AVI or TS is therefore
offered as an MP4.

Trimming needs Windows 10 version 2004. Everything else runs on older builds.

## Settings

`%AppData%\Iris\settings.json` holds volume, language, what happens when a file ends, and the
window's place. Deleting it resets everything. `IRIS_PROFILE=<folder>` uses another folder, for
trying things out: such a run has its own settings, does not join a running window and does not
touch the registry.

Speed is kept from file to file but never saved. A fresh launch at 1.75× would be a nasty surprise.

**Languages** are one table in `loc.rs`, English and German side by side, so a missing translation
does not compile. Switching is live. Numbers follow the language, not the Windows region. The texts
Windows shows, the right-click entry and the type names, are written to the registry again.

## Deliberately not included

A media library, playlists, streaming, codec packs, auto-update, telemetry, and any kind of
account. Each of those is what turns a video player into an application you have to manage.

## Known limitations

- **No reverse frame step**, see above.
- **No subtitle or audio track selection yet.** libvlc has already parsed those tracks; Iris does
  not yet ask for them. This is the biggest gap.
- **Clips are limited to what Windows can decode.** It has no decoder for AC-3 sound, for example,
  and cannot open OGG, OGV, OPUS or FLV files at all.
- **The controls are custom-drawn**, so there is no keyboard focus traversal and screen readers see
  very little of them.
