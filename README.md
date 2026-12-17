# ngmog

A waveform viewer and calculator for ngspice raw files, written in Rust (egui).

![AC analysis in three strips (dB, phase, current): a vertical marker, a horizontal marker at -3 dB, two point markers and the difference between them](docs/ac-markers.png)

![Transient analysis: a small file is plotted on open, voltages and currents in separate strips](docs/transient.png)

Install with Rust 1.88 or newer (Fedora: `sudo dnf install cargo`; elsewhere
[rustup](https://rustup.rs)). File dialogs go through the desktop portal
(xdg-desktop-portal). ngspice is only needed to run netlists.

```sh
cargo install --git https://github.com/sarthakmmishra/ngmog   # puts ngmog in ~/.cargo/bin
```

or from a clone:

```sh
cargo build --release
target/release/ngmog out.raw [more.raw ...]     # view raw files
target/release/ngmog deck.cir                   # run ngspice, then view what it wrote
target/release/ngmog info out.raw               # list plots and vectors
target/release/ngmog calc ac.raw 'phaseMargin(v(out))' 'bandwidth(v(out))'
target/release/ngmog calc tran.raw -p tran1 --csv 'deriv(v(out))'
```

## What it reads

- Binary and ASCII raw files, real (tran, dc, op) and complex (ac, noise, sp).
- **Every plot in a file**: `set appendwrite` + several `write`s gives one file with
  op1, ac1, tran1 ... all browsable.
- **Sweep families**: consecutive plots with the same vectors (`foreach` / `alter`
  loops) become one plot with several runs; a nested `.dc` sweep is split where the
  inner sweep restarts and each run is labelled by the outer source (`v(g)=1.5`).
- Files cut short while ngspice is still writing load the points that are there.

## Running ngspice

Type or browse a netlist in the top bar and press **Run ngspice** (F5).
A deck without a `.control` block is run as `ngspice -b -r <deck>.raw <deck>`;
a deck with one is run as `ngspice -b <deck>` and every `.raw` it wrote is loaded.
Output goes to the *ngspice log* tab of the bottom drawer (ctrl-J). Note that ngspice skips `.meas` when `-r`
is used — use the calculator instead, or write the raw from a `.control` block.

Open raw files are watched: re-running a simulation anywhere reloads them, keeping
traces, markers and definitions (traces are re-bound by name). The curves from before
the reload stay on screen faintly, to compare with the new run (*View ▸ Clear previous
run*, or turn it off in *View ▸ Settings*). The ■ button stops a running ngspice.

Raw files over 16 MiB load in the background. Long traces are drawn from a min/max
pyramid, so zooming a million-point transient stays smooth.

## Plotting

Click a signal to plot it in the current strip (AC signals as dB20), shift-click for a
new strip, right-click for phase / magnitude / real / imag / Bode / derivative.
Strips stack vertically; strips with the same sweep variable share an X axis, so a
transient and an AC analysis can be on screen together. Log frequency axes come from
the raw file. A strip takes one unit: plotting a current into a strip of voltages
starts a new strip. Raw and netlist files can be dropped on the window.

The icon bar under the menus holds open/reload, the netlist and Run, the signals
panel and drawer toggles, fit / zoom back, the marker tools, settings and help.
New strip, new tab and CSV/PNG export are in the menus. *File ▸ Save plot as SVG* writes the strips as vectors;
*View ▸ Settings* (the gear icon) has a light theme for slides and printing, the interface size, the trace width and whether a reload keeps the previous run. They are saved in `~/.config/ngmog/settings.json`.

**Tabs.** ctrl-T (or *View ▸ New tab*) opens another viewer tab with its own strips,
markers and zoom; tabs appear above the plot once there are two. Double-click a tab
to rename it, right-click to duplicate or close, ctrl-PgUp/PgDn to switch.

| | |
|---|---|
| wheel | zoom X about the pointer |
| shift-wheel, or wheel over the Y labels | zoom Y of that strip |
| left- or middle-drag | pan |
| right-drag | box zoom |
| right-click | menu: markers here, delete marker, zoom out / back, fit, auto Y |
| right-click a trace or its legend | statistics, spectrum (FFT), SNR / SINAD / SFDR / ENOB / THD, runs shown, compare with another file, remove |
| ctrl-click a legend entry | statistics over the visible range: avg, rms, min, max, pp, integral |
| click a run in the legend | hide / show that run of a sweep |
| F / Backspace | fit all / zoom back |
| ctrl-Z / ctrl-shift-Z | undo / redo changes to traces, strips, markers, runs shown and differences |
| click trace or legend, Del | select, remove |
| N | new strip |

Zoom and pan stay on the data: X never goes past the first and last sample, and a
zoomed Y stays within the strip's data range. Zooming Y all the way out returns the
strip to auto-scale, which follows the visible data.

## Markers

Press a key over the plot, or pick a marker tool in the icon bar and click
(shift-click keeps the tool armed, Esc disarms it).

| key | marker |
|---|---|
| V | vertical marker: value of every trace in its strips |
| H | horizontal marker: every crossing of that level |
| M / shift-M | point marker on the nearest (or selected) trace / at its visible peak |
| click | select a marker: its window sets name, exact position and colour |
| ctrl-click another | difference from the selected marker: Δx, Δy, slope (per decade on log axes) |
| drag, arrow keys | move a marker (point markers slide along their trace; arrows step one sample) |
| Del | delete the selected marker |
| D / shift-D | delete the marker under the pointer / all markers |

The *Markers* tab of the drawer lists every reading; **Copy table** puts it on the clipboard as TSV.

## Calculator

Type an expression in the one-line calculator under the plot (E focuses it). The
context box on its left picks the plot names refer to; clicking a strip sets it to
that strip's plot. Enter plots a waveform (shift-Enter in a new strip) or prints a
number with its unit beside the input; ctrl-Enter only prints. Up/Down recall
history; the *Results* tab of the drawer keeps every result.
`name = expr` defines a signal that can be used in other expressions and is listed
under *Definitions*; `name =` deletes it.

- Names: `v(out)`, `i(vdd)`, `v(a,b)`, bare node names, `v1#branch`, `"odd name"`,
  another plot `ac1:v(out)`, another file `"run2.raw:tran1:v(out)"`.
- Numbers take SPICE suffixes: `2.2u`, `10meg`, `1k`. As in SPICE, `M` is milli, so
  results print mega as `Meg` and every printed number can be pasted back.
  Phase is in degrees.
- Waves on different grids are interpolated onto the union of their samples. Waves
  over different sweeps (time and frequency) are not combined.
- On a sweep family every function applies per run; scalar results print per run. A
  run where a measurement fails (no crossing, ...) gives `NaN` and the others still count.
  Runs of a `foreach`/`alter` loop are named by a vector that is constant per run
  (`v(vdd)=1.8`) when there is one.
- Measurements are time-weighted on the exact samples, matching ngspice `.meas`.
- Descending sweeps (`.dc V1 5 0 -0.5`) are stored ascending.
- Results that would be silently wrong are errors instead: `value()` outside the data,
  real-only measures on complex AC data (take `mag()`/`db20()` first), margins of an
  inverted loop gain, `fallTime(w, 90, 10)`, a settling time at the very end of the run.

Edge measures (`riseTime fallTime slewRate`) use the initial and final values as the
0/100% levels, so overshoot does not move them (a periodic signal uses its extremes).
`bandwidth(w)` is the low-pass −3.01 dB corner relative to the lowest-frequency gain;
`bandwidth(w, 3, 'high')` and `bandwidth(w, 3, 'band')` measure the other kinds.
`settlingTime(w, 2, 1u)` is the time from 1 µs until w stays within 2% of its final value.
`thd(w, f0)` uses the last whole periods of f0 in w, so the record need not be trimmed.

Functions (see *Help ▸ Calculator functions* in the app):

| group | functions |
|---|---|
| math | `abs sqrt exp ln log10 log sin cos tan atan pow min max` |
| complex | `mag db20 (db, vdb) db10 phase (ph, vp) phaseUnwrap (cph) real imag conj` |
| transforms | `deriv integ clip shift sample xval fft thd` |
| measures | `ymax ymin xmax xmin pp avg rms integral value cross ncross delay riseTime fallTime slewRate overshoot settlingTime frequency period dutyCycle` |
| AC | `bandwidth unityGainFreq (ugf) phaseMargin gainMargin gainAt` |
| spectrum | `snr sinad sfdr enob` (coherent over the last whole periods of f0, like `thd`) |
| eye | `eye(w, ui)` overlays each unit interval; `eyeHeight eyeWidth jitter` |
| plots | `xy(a, b)` (b against a), `digital(w[, vth])` (a logic lane), `bus(b0, b1, ...[, vth])` (hex values) |
| checks | `monotonic(w)`, `inBounds(w, lo, hi)` (waves or numbers), `maxDev(w, ref)` |
| sweeps | `sweep(m)` (one number per run against the swept parameter), `mean stddev histogram yield(m, lo, hi)` |
| files | `infile('run2.raw', expr)` or `infile(2, expr)`: expr in another open file |

Examples:

```
db20(v(out)/v(in))
phaseMargin(v(out))                       # v(out) = loop gain
cross(v(out), 0.5, 1, 'rise') - cross(v(in), 0.5, 1, 'rise')
delay(v(clk), v(q))
riseTime(clip(v(out), 1u, 3u), 10, 90)
db20(fft(clip(v(out), 10u, 20u)))
thd(v(out), 1meg)
p = v(vdd) * -i(vdd)
```

On the command line each expression is reported on its own (a failing one doesn't stop
the rest), and `name = expr` works there too:

```
ngmog calc tran.raw 'p = v(vdd) * -i(vdd)' 'avg(p)' 'ymax(p)'
```

A result with one number per run (e.g. `bandwidth(v(out))` on a Monte Carlo family) gets
*plot vs sweep*, *histogram* and *mean, σ* buttons in the Results tab.

## Measures

The *Measures* tab of the drawer is a list of expressions with optional min/max limits
(SPICE suffixes allowed). **Add the calculator expression** adds what is typed in the
calculator. Every reload or run checks them again: each shows PASS or FAIL, the tab
counts failures, and the status line says how many failed. On a sweep every run must
pass; a run that gives `NaN` fails.

The list is saved in the session, so a script can check a simulation:

```
ngspice -b -r tran.raw tran.cir && ngmog check tran.raw     # exit status 1 if any fails
```

## xschem

`ngmog --listen` (or *View ▸ Listen for xschem*) accepts gaw-style commands on
127.0.0.1:2020 (`--listen=PORT` for another port), one per line, with one reply line
each (`ok` or `error: ...`):

```
table_set rc.raw            # the file the next nets come from (opened if needed)
copyvar v(out) sel #ff0000  # plot it (gaw's command; the colour is ignored)
plot db20(v(out)/v(in))     # any calculator expression
open other.raw
```

This follows the protocol xschem uses for gaw, but has not been tried with xschem
itself. Commands are answered while the window draws frames: a minimised window
answers late. Any local program can connect while it listens.

## Sessions

Tabs, traces, strips, markers and their difference, definitions, measures, hidden runs and the X zoom are saved on exit to
`<first file>.raw.ngmog.json` and restored when that file is opened again
(*File ▸ Save session* saves now).

## Tests

`cargo test`. `tests/data/gen.sh` regenerates the raw files and the ngspice `.meas`
reference logs that the calculator tests compare against.

## License

MIT: see [LICENSE](LICENSE).
