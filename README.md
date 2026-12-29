# Marstek Monitor

A Windows desktop app that monitors **Marstek Venus C / D / E** home batteries over the local network, written in Rust with [GPUI](https://gpui.rs).
It talks to the battery directly through the **Marstek Open API (Local API)**: JSON-RPC over UDP, port 30000. No cloud needed.
A personal alternative to [MarsTip](https://github.com/jsys/marstip).

![dashboard](docs/dashboard.png)

## Features

- **Device discovery** by UDP broadcast (`Marstek.GetDevice`) on every network interface, or a manual IP address.
- **Dashboard**: SOC, remaining/rated capacity, battery power, **time left** to the reserve or until full, grid power from the CT meter (with phases), PV (Venus D), on-grid/off-grid (EPS), operating mode, temperature, energy counters, Wi‑Fi, and a power chart of the last 10 minutes.
- **A clear offline state**: the exact error (e.g. `ES.GetStatus: no response from 192.168.1.50:30000 within 4s`), a countdown to the next attempt, "Retry now" and things to check. The last received data stays on screen, marked as stale.
- Automatic refresh (every 15 s by default), with exponential back-off up to 60 s while the battery does not answer.
- **Demo mode** with a built-in simulator, and the same simulator as a separate program.
- A log in the window and in `%APPDATA%\marstek-monitor\marstek-monitor.log`.

The app **only reads** (`*.GetStatus`, `ES.GetMode`, `Marstek.GetDevice`); it never changes the battery's settings.

## Enabling the Local API

1. Connect the battery to the home network (Wi‑Fi or Ethernet) and to your account in the **Marstek** app.
2. In the app open the device → device settings → **Open API / Local API** (the name varies with app and firmware versions).
3. Turn it on and keep **UDP port 30000**: the spec allows others, but part of the firmware works with 30000 only.
4. Preferably reserve the battery's IP address in the router.

If there is no such item, update the battery's firmware in the Marstek app.

> From the Marstek documentation: enabling the Open API may turn off some built-in functions of the device to avoid conflicting commands.

## Installing

Run `Marstek-Monitor-Setup-<version>.exe` (see [Building](#building)). It installs for the current user, without administrator rights.
If the old Electron version (0.1) is installed, the installer offers to remove it; the settings are shared and stay.

The installer is not signed, so SmartScreen may warn on the first start ("More info" → "Run anyway"). Windows Firewall may ask about network access: allow it for private networks.

## Building

Needs the Visual Studio C++ build tools and [rustup](https://rustup.rs), which picks the Rust version from `rust-toolchain.toml`.

```powershell
cargo run --release              # the app
cargo run --release -- --demo    # with the built-in simulator
cargo test
```

The installer also needs NSIS 3 (`winget install NSIS.NSIS`) and ends up in `target\installer`:

```powershell
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

### The simulator

A fake battery on the network, with every documented method, changing values and the quirks of the real one:

```powershell
cargo run --bin marstek-simulator -- --model "VenusE 3.0" --fw 148
```

| Option | Meaning |
|---|---|
| `--port 30000`, `--host 0.0.0.0` | Where to listen |
| `--model VenusE`, `--fw 155` | `VenusD` has PV; `"VenusE 3.0"` has no `bat_power` |
| `--gap 800` | Ignore requests sooner than 800 ms after the last reply, like the real device |
| `--drop 0.2` | Lose 20 % of the requests |
| `--silent` | Never answer |

Run it on another PC and discovery finds it. On the same PC enter `127.0.0.1` and set the local port to `0`.

## Settings

| Field | Default | |
|---|---|---|
| Battery IP address | — | IPv4 |
| Device UDP port | 30000 | As set in the Marstek app |
| Local port | `auto` | The device port first, a random one if it is taken; `0` = always random |
| Poll interval | 15 s | At least 3 s. One poll is 4–7 requests with a pause of 1 s between them |
| Reserve SOC | 10 % | The discharge floor "time left" counts down to. Use the value from the Marstek app |
| Response timeout | 4 s | Per request |
| Demo mode | off | The simulator instead of a battery |

They are stored in `%APPDATA%\marstek-monitor\settings.json`.

## Protocol notes from a real device

Measured on a **VenusE 3.0, firmware 148**:

- **It ignores a request that comes right after the previous answer.** Without a pause every second request times out; with 1 s all succeed. So requests go strictly one at a time with a pause of 1 s, and a timed-out one is retried once while online.
- **`ES.GetStatus` has no `bat_power`.** The battery power is then estimated from the AC side, `pv − ongrid − offgrid`, and shown with "≈".
- `bat_capacity` is already in Wh and `bat_temp` in °C (the factors of the HA integration for HW 3.0 / fw ≥ 139 do not apply). Old HW 2.0 firmware (< 154) is scaled by the table of the HA integration, and capacity and temperature are checked for plausibility.
- `EM.GetStatus` also returns `input_energy` / `output_energy`, which are not documented.
- `PV.GetStatus` on a Venus E answers `-32601 Method not found`: only Venus D has PV.

**Time left** is not part of the API. It is computed from the average battery power of the last 5 minutes: `(remaining − reserve) / |power|` while discharging, `(rated − remaining) / power` while charging. Inverter losses and the slower charge near 100 % are ignored. Below 20 W no time is shown.

**Signs**: battery power > 0 is charging, CT power > 0 is importing from the grid.

Sources: [Marstek Device Open API Rev 1.0 (PDF)](https://github.com/jsys/marstip/blob/main/MarstekDeviceOpenApi.pdf), [ha-marstek-local-api](https://github.com/jaapp/ha-marstek-local-api), [MarsTip](https://github.com/jsys/marstip).

## Code

```
src/lib.rs            everything below the window
  protocol.rs         UDP JSON-RPC client and discovery
  monitor.rs          the poll loop: online/offline, retries, back-off, time left
  scaling.rs          units by model and firmware
  simulator.rs        the fake device
  settings.rs         settings.json
src/main.rs           the window (GPUI + gpui-component)
  app/                dashboard, chart, settings sheet
  theme.rs            shadcn/ui neutral dark
src/bin/              marstek-simulator
tests/                client and monitor against the simulator over real UDP
installer/            NSIS script and its build
```

`cargo run --features driver` with `GPUI_KIT_DRIVER=stdin` lets a script click through the window and take screenshots; `MARSTEK_USERDATA` moves settings and log elsewhere.
