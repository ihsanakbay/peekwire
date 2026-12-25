<img src="design/peekwire-icon-1024.png" alt="" width="96">

# Peekwire

A small macOS app that shows the HTTP and HTTPS requests of iOS Simulators, Android emulators and
the apps on your Mac, and lets you change them on the way. Written in Rust, with
[Rune](https://github.com/anomalyco/rune) for the window.

![The list of requests with the JSON of a response](docs/screenshots/requests.png)

## What it does

- **Record** requests and responses, sorted by device, app, domain and path in the sidebar.
- **Search** addresses, or everything: headers, bodies and WebSocket messages too.
- **Filter** the list by type, errors, slow responses, mocks, method or status.
- **Mock** a response: Peekwire answers in place of the server. Group mocks and switch between
  scenarios.
- **Break** on a request or a response, edit it, then continue or abort it.
- **Slow down** a request as if on Edge, 3G or LTE, or cut its connection.
- **Reroute** requests to another server, such as staging or one on your Mac.
- **Read** bodies as folded, highlighted JSON, text or images, and find text in them. JSON Web
  Tokens are decoded, with a note if they had expired.
- **Follow** the messages of a WebSocket while they pass.
- **Compare** a request with another one or with a mock.
- **Tidy up:** pin the devices, apps, domains and paths you need, and hide the apps and domains you
  do not.
- **Share** a request as cURL, or those of a device, app, domain or path as a HAR file.
- **Save** a session to a file and open it again later.
- **Connect Claude Code**, which can then look at the requests and make mocks.

| | |
|---|---|
| ![The editor of a mock](docs/screenshots/mock.png) **Mock** a response | ![A request that a breakpoint holds back](docs/screenshots/breakpoint.png) **Break** on a request and edit it |
| ![The messages of a WebSocket](docs/screenshots/websocket.png) **Follow** a WebSocket | ![The differences between two responses](docs/screenshots/compare.png) **Compare** two responses |

The requests in the pictures are made up.

## Install it

Download the `.dmg` from the
[releases](https://github.com/ihsanakbay/peekwire/releases/latest) and drag Peekwire to
Applications. It needs a Mac with Apple silicon. From then on it updates itself: it looks for a new
version every hour, downloads it and installs it when you quit, or right away if you choose
**Restart**.

## Run it from the source

You need a Mac with a recent stable Rust and the Xcode command line tools. iOS Simulators need
Xcode, Android emulators need the Android SDK (in `ANDROID_HOME` or `~/Library/Android/sdk`).
Peekwire is made and tested on macOS 27. Older versions are untested.

```sh
git clone https://github.com/ihsanakbay/peekwire.git
cd peekwire
cargo run --release -p peekwire-app
```

The proxy listens on `127.0.0.1:9191`, unless you choose another port in the settings. Closing the
window does not stop recording: the Dock icon opens it again, and quitting the app ends it.

### As an app

Rune's own tool builds a `Peekwire.app`. Its icon needs Xcode. Install the tool once, from the
commit that Rune is pinned to, then build:

```sh
cargo install --git https://github.com/anomalyco/rune \
  --rev 080b6271e3f0d3e15b2d7c0a718265217a6a8084 --locked rune-cli
rune bundle -p peekwire-app
```

The app is in `target/bundle`. It is not signed with a Developer ID, so it is for your own Mac:
other Macs refuse to open it at first. It does not update itself either. Only
[releases](#release-a-version) do both.

## Connect

### iOS Simulator

Press **Connect Simulator**. Peekwire installs its certificate in every booted simulator and, while
one is booted, points the Mac's proxy at itself. Simulators that start later connect on their own.
Apps that were already open have to be opened again.

Press **Disconnect** to stop. If you quit without it, Peekwire connects again at its next start.

### Android emulator

The same button connects emulators, each through a port of its own.

- **"Google APIs" system image:** nothing else to do.
- **"Google Play" system image:** you install the certificate yourself, and your app has to accept
  it. **Set Up Android…** in the sidebar shows the steps. Until then, apps on that emulator cannot
  open HTTPS addresses while Peekwire is connected.

### Apps on this Mac

Press **Mac**, and again to stop. This too is remembered for the next start.

Apps are listed with the servers they connect to, but their HTTPS stays encrypted. To read it,
right-click an app and choose **Read HTTPS of …**, then quit the app and open it again. The first
time, macOS asks for your password to trust Peekwire's certificate.

Tools such as curl, Node and Python ignore the Mac's proxy, so point them at Peekwire:

```sh
curl -x http://127.0.0.1:9191 \
  --cacert ~/Library/Application\ Support/peekwire/peekwire-ca.pem \
  https://example.com
```

`--cacert` is only needed while Peekwire reads the HTTPS of curl.

### Servers on this Mac

Apps that reach a server at `127.0.0.1` leave the Mac's proxy out, so Peekwire does not see them.
Either use `localhost` in the app, or let Peekwire stand in for the server: right-click **All
requests** in the sidebar, choose **New Local Server…** and use the port it shows in the app instead.

### Without the window

`peekwire-cli` prints the requests that reach it. It listens on port 9090 and leaves the Mac's proxy
alone, so it only sees what you point at it. The arguments name the Mac apps whose HTTPS it reads:

```sh
cargo run -p peekwire-cli -- curl
```

Then, in another terminal:

```sh
curl -x http://127.0.0.1:9090 \
  --cacert ~/Library/Application\ Support/peekwire/peekwire-ca.pem \
  https://example.com
```

## Mocks, breakpoints, slowdowns and reroutes

Right-click a request, a domain or a path, or select a request and open **Actions** in the toolbar.
Mocks, breakpoints and slowdowns are for one address, and mocks and breakpoints also for one method:

- `*` stands for any text: `https://api.example.com/users/*`
- Without a `?` in the address, any query fits.

The switches in the sidebar turn each of them on and off.

### Mocks

The first mock that fits answers. Drag mocks in the sidebar to change their order.

- **Quick Mock** in a request's menu answers with a 401, a 500, an empty list or not at all, from the
  next request on.
- **App** limits a mock to one app.
- **Use a File…** takes the body from a file. Peekwire reads it again for every request.
- **Group** keeps mocks together below a name, with one switch for all of them.

A scenario remembers which mocks of a group are on, such as those for a guest or for a full cart.
Turn on the ones you want, right-click the group and choose **New Scenario…**. From then on a click
on the scenario turns them on and the others of the group off.

### Breakpoints

A breakpoint holds the request or its response until you press **Continue** or **Abort**. Most apps
give up after 60 seconds.

### Slowdowns

A slowdown waits before the request goes on, limits how fast the response arrives, or cuts the
connection. It works on mocks too. When several fit, the longest delay and the lowest speed count,
and responses that share a slowdown share its speed. The app still believes that it is online.

### Reroutes

A reroute replaces the start of an address: with `https://api.example.com` → `http://localhost:3000`,
a request to `https://api.example.com/users` goes to `http://localhost:3000/users`. The app notices
nothing, and the list shows the address that the app asked for. Cookies and tokens go to the other
server too, so only use servers that you trust. Mocks, breakpoints and slowdowns are for the address
that the app asked for.

## Claude Code

Choose **Connect Claude Code…** in the Request menu, turn it on and run the command that it shows.
Claude Code can then list the requests, look at them, make mocks, and switch mocks on and off. It
does not ask you first. Its mocks are in the group **Claude**, so one switch turns all of them off.
It cannot touch what a breakpoint holds back. With **Claude Code only reads** in the settings, it
cannot make or switch mocks either.

- Only programs on this Mac that know the token in the command can connect. The server listens on
  `127.0.0.1:9193` while it is on, also after the next start.
- Peekwire hides cookies, passwords and tokens that it recognizes by their name, and JSON Web Tokens.
  Everything else that Claude Code looks at is sent to Anthropic, so do not connect it while you
  record data that must stay on your Mac.

## Settings

⌘, or the button at the right end of the toolbar opens them in a window of their own:

<img src="docs/screenshots/settings.png" alt="The connections in the settings" width="600">

- **General:** a light or dark look, whether Peekwire opens when you log in, which only works in the
  app and not with `cargo run`, and whether it looks for updates by itself.
- **Shortcuts:** the one that starts and stops recording from any app, which you can change, and those
  that work in Peekwire.
- **Connections:** the switches for simulators, the Mac and Claude Code, whether Claude Code only
  reads, and the Mac apps whose HTTPS Peekwire reads.
- **Certificate:** shows its file in the Finder, and has the Mac stop trusting it.
- **Ports:** where the proxy listens and where Claude Code connects. New ones count from the next
  start on. For a new Claude Code port, run `claude mcp remove peekwire` and then the new command.
- **Limits:** how many requests Peekwire keeps, and how much memory it takes for their bodies.
- **Contact:** a form that opens a new issue on GitHub, and in releases the licenses of the software
  that Peekwire is made with.

## Sessions

Requests are gone when you quit, unless you save them with ⌘S. ⌘O opens the file and adds its
requests to the list, each at its time. Hidden apps and domains are left out of the file.

The file is an HTTP Archive (HAR), so Peekwire also opens those that browsers and other proxies
write, and they open Peekwire's. It holds everything that was sent, passwords and tokens too.

## Shortcuts

The menu bar has these and everything else that you can do with the list or the selected request.

| Keys | |
|---|---|
| ⌘P | Find requests, commands, devices, apps, domains, mocks, scenarios, breakpoints, slowdowns and reroutes |
| ⌘F | Search the list, or the body you are looking at |
| ⌘R | Start or stop recording |
| ⌃⌥⌘R | The same, from any app. The settings change it |
| ⌘K | Clear the list |
| ⌘S | Save the session, or what the open dialog edits |
| ⌘O | Open a session |
| ⌘, | Settings |

## Limits

- Apps that accept only their own certificate (certificate pinning) cannot connect while Peekwire
  reads their HTTPS. Their connections are listed as **Rejected**, without the requests in them.
- Mocks, breakpoints and slowdowns do not apply to WebSockets. The last 10,000 messages of each are
  kept, and messages over 1 MB pass through without being recorded.
- Mocks and reroutes for HTTPS addresses need an app whose HTTPS Peekwire reads.
- The signatures of JSON Web Tokens are not checked.
- Slowdowns do not limit uploads.
- Bodies over 10 MB pass through without being recorded. Above 500 MB in total, the oldest bodies
  are dropped, and above 100,000 requests the oldest requests. The settings change both limits.
- Processes of other users, such as the system's own services, are not listed.

## What it changes on your Mac

- **Proxy settings:** set while something is connected and restored afterwards, also after a crash.
- **Files:** everything that Peekwire remembers is in `~/Library/Application Support/peekwire`:
  pins, mocks, breakpoints, slowdowns, reroutes, local servers, the Mac apps whose HTTPS it reads,
  what was connected, the token for Claude Code, the settings, the layout, on how many days you used
  it and the certificate. Updates wait in `~/Library/Caches/com.ihsanakbay.peekwire`.
- **Certificate:** made on your Mac, for you only. Never share `peekwire-ca-key.pem`: whoever has it
  can read the HTTPS of every device that trusts the certificate. **Stop Trusting…** in the settings
  has the Mac no longer trust it. It stays in the keychain, where Keychain Access can delete it.
- **Simulators and emulators:** they keep the certificate after **Disconnect**. Erasing one
  removes it.

### Remove Peekwire

1. Turn off **Open at login** in the settings, choose **Stop Trusting…** there, press **Disconnect**
   and quit.
2. Delete **Peekwire CA** in Keychain Access.
3. Run `claude mcp remove peekwire` if you connected Claude Code.
4. Delete the app, `~/Library/Application Support/peekwire` and
   `~/Library/Caches/com.ihsanakbay.peekwire`.
5. Erase the simulators and emulators that were connected, or leave them: without the key that you
   just deleted, nobody can use the certificate.

## Work on it

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all --check
```

| Folder in `crates` | |
|---|---|
| `peekwire-engine/src/proxy` | The intercepting proxy, mocks, breakpoints, slowdowns and reroutes. |
| `peekwire-engine/src/simulator` | Connects simulators, emulators and the Mac, and restores their settings. |
| `peekwire-app/src/claude` | What Claude Code connects to, and what it gets to see. |
| `peekwire-app/src/exchanges` | The recorded requests and the formats they are shown and shared in. |
| `peekwire-app/src/saved` | What Peekwire remembers for the next start. |
| `peekwire-app/src/ui` | The parts of the window. `src/app.rs` holds its state. |
| `peekwire-cli` | The proxy without a window. |

The engine knows nothing about the window or Rune: it only reports what it sees as events.

### Release a version

Raise `version` in `crates/peekwire-app/Cargo.toml` and push to `master`. GitHub tests every push and
pull request. If the version on `master` is new, it also signs the app, has Apple notarize it and
[releases](https://github.com/ihsanakbay/peekwire/releases) it, where the installed copies find it.
`.github/workflows/release.yml` does all of that, with these from the repository's settings, under
**Secrets and variables → Actions**:

| Secret | |
|---|---|
| `MACOS_CERTIFICATE` | The Developer ID Application certificate with its key, as a `.p12` in Base64 |
| `MACOS_CERTIFICATE_PASSWORD` | The password of that `.p12` |
| `APPLE_NOTARY_KEY` | The text of a `.p8` team key for the App Store Connect API |
| `APPLE_NOTARY_KEY_ID`, `APPLE_NOTARY_ISSUER_ID` | The two IDs beside that key |
| `UPDATE_SIGNING_KEY` | The seed that `rune-update-sign keygen` writes. Without it, installed copies accept no more updates, so keep a copy |

| Variable | |
|---|---|
| `PEEKWIRE_TEAM_ID` | The ID of the Apple developer team |
| `PEEKWIRE_UPDATE_KEY` | The `public_key_hex` that `rune-update-sign keygen` prints |

A release has a page with the licenses of all packages, which `scripts/make-licenses.sh` writes. It
stops at a license that is not in `crates/peekwire-app/about.toml`: look at what it asks for before
you add it.

Rune is pre-release and pinned to one commit. When you update it, change all four `rev` lines in
`crates/peekwire-app/Cargo.toml` and the one in [As an app](#as-an-app) together.

## License

[MIT](LICENSE). The packages that Peekwire is made with keep their own licenses.
