<img src="design/peekwire-icon-1024.png" alt="" width="96">

# Peekwire

A small macOS app that shows and changes the HTTP and HTTPS requests of iOS Simulators, Android
emulators and Mac apps. It is written in Rust and uses [Rune](https://github.com/anomalyco/rune) for
its interface.

![The list of requests with the JSON of a response](docs/screenshots/requests.png)

## What it does

- **Record** requests and responses, sorted by device, app, domain and path in the sidebar.
- **Search** addresses, headers, bodies and WebSocket messages.
- **Filter** the list by type, errors, slow responses, mocks, method or status.
- **Mock** a response, so Peekwire answers instead of the server. Group mocks and switch between
  scenarios.
- **Pause** a request or a response with a breakpoint, edit it, then continue or abort it.
- **Slow down** requests to the speed of Edge, 3G or LTE, or cut their connection.
- **Reroute** requests to another server, such as staging or one on your Mac.
- **Read** bodies as JSON, text or images, and search in them. Peekwire also decodes JSON Web Tokens
  and shows if they had expired.
- **Follow** WebSocket messages live.
- **Compare** a request with another one or with a mock.
- **Tidy up** the sidebar: pin what you need, and hide apps and domains you do not.
- **Share** one request as cURL, or all requests of a device, app, domain or path as a HAR file.
- **Save** a session to a file and open it again later.
- **Connect Claude Code**, so it can view requests and create mocks.

| | |
|---|---|
| ![The editor of a mock](docs/screenshots/mock.png) **Mock** a response | ![A request that a breakpoint holds back](docs/screenshots/breakpoint.png) **Pause** a request and edit it |
| ![The messages of a WebSocket](docs/screenshots/websocket.png) **Follow** a WebSocket | ![The differences between two responses](docs/screenshots/compare.png) **Compare** two responses |

The requests in the pictures are made up.

## Install it

Download the `.dmg` from the
[releases](https://github.com/ihsanakbay/peekwire/releases/latest) and drag Peekwire to
Applications. You need a Mac with Apple silicon and macOS 26 or later.

Peekwire updates itself. It checks for a new version every hour, downloads it, and installs it when
you quit. Choose **Restart** to install it right away.

## Run it from the source

You need a recent stable version of Rust and the Xcode command line tools. iOS Simulators need Xcode.
Android emulators need the Android SDK, in `ANDROID_HOME` or `~/Library/Android/sdk`. Peekwire needs
macOS 26 or later and is tested on macOS 27 only.

```sh
git clone https://github.com/ihsanakbay/peekwire.git
cd peekwire
cargo run --release -p peekwire-app
```

The proxy listens on `127.0.0.1:9191`. You can change the port in the settings. Peekwire keeps
recording when you close the window. Click its Dock icon to open the window again.

### As an app

Rune's command line tool builds `Peekwire.app`. You need Xcode for the app icon. Install the tool
once, then build:

```sh
cargo install --git https://github.com/anomalyco/rune \
  --rev 080b6271e3f0d3e15b2d7c0a718265217a6a8084 --locked rune-cli
rune bundle -p peekwire-app
```

The app is in `target/bundle`. Use it on your own Mac only: it is not signed with a Developer ID, so
other Macs will block it. It also does not update itself. For an app that is signed and updates
itself, download a [release](https://github.com/ihsanakbay/peekwire/releases).

## Connect

### iOS Simulator

Press **Connect Simulator**. Peekwire installs its certificate in every running simulator. It also
sets itself as the Mac's proxy while a simulator is running. Simulators that you start later connect
automatically. If an app was already open, quit it and open it again.

Press **Disconnect** to stop. If you quit Peekwire while connected, it connects again the next time
you open it.

### Android emulator

The same button connects emulators.

- **"Google APIs" system image:** you do not need to do anything else.
- **"Google Play" system image:** you need to install the certificate yourself and let your app trust
  it. **Set Up Android…** in the sidebar shows the steps. Until you do this, apps on the emulator
  cannot open HTTPS addresses while Peekwire is connected.

Press **Disconnect** before you close an emulator. If you close it while it is connected, it keeps
Peekwire's proxy and has no internet the next time. To fix this, start it and connect Peekwire again.

### Apps on this Mac

Press **Mac** to start, and press it again to stop. Peekwire remembers this the next time you open it.

At first, you only see which servers an app connects to, because HTTPS is encrypted. To see the
requests, right-click the app and choose **Read HTTPS from …**. Then quit the app and open it again.
The first time, macOS asks for your password to trust Peekwire's certificate.

Tools such as curl, Node and Python ignore the Mac's proxy. Give them Peekwire's address yourself:

```sh
curl -x http://127.0.0.1:9191 \
  --cacert ~/Library/Application\ Support/peekwire/peekwire-ca.pem \
  https://example.com
```

You only need `--cacert` while Peekwire reads HTTPS from curl.

### Servers on this Mac

Requests to `127.0.0.1` skip the Mac's proxy, so Peekwire does not see them. There are two ways to
fix this:

- Use `localhost` instead of `127.0.0.1` in your app.
- Right-click **All requests** in the sidebar and choose **New Local Server…**. In your app, use
  the address that this window shows. Peekwire forwards the requests to your server.

### Without the window

`peekwire-cli` prints requests in the terminal. It listens on port 9090 and does not change the Mac's
proxy, so it only sees requests that you send to it. List the apps it should read HTTPS from:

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

To create one, right-click a request, a domain or a path. You can also select a request and open
**Actions** in the toolbar. Turn them on and off in the sidebar.

Mocks, breakpoints and slowdowns apply to the address you enter. Mocks and breakpoints also apply to
one method only.

- `*` matches any text: `https://api.example.com/users/*`
- An address without a `?` matches any query.

### Mocks

If several mocks match a request, the first one answers. Drag mocks in the sidebar to change their
order.

- **Quick Mock** in a request's menu creates a mock with one click: a 401, a 500, an empty list or no
  answer.
- **App** limits a mock to one app.
- **Use a File…** uses a file as the body. Peekwire reads the file again for each request.
- **Group** puts mocks under one name, with one switch for all of them.

A scenario remembers which mocks in a group are on. For example, you can have one for a guest and one
for a full cart. To create one, turn on the mocks you want, right-click the group and choose
**New Scenario…**. Click a scenario to turn on its mocks and turn off the others in the group.

### Breakpoints

A breakpoint pauses a request or its response until you press **Continue** or **Abort**. Most apps
stop waiting after 60 seconds.

### Slowdowns

A slowdown delays a request, limits the download speed or cuts the connection. It also works with
mocks. If several slowdowns match, Peekwire uses the longest delay and the lowest speed. Responses
with the same slowdown share its speed. The app still thinks it is online.

### Reroutes

A reroute sends requests to a different server. For example, with `https://api.example.com` →
`http://localhost:3000`, a request to `https://api.example.com/users` goes to
`http://localhost:3000/users`.

The app does not notice this, and the list still shows the original address. Mocks, breakpoints and
slowdowns also use the original address. Cookies and tokens go to the new server too, so only use
servers you trust.

## Claude Code

Claude Code connects to Peekwire over MCP (Model Context Protocol). To set it up, open
**MCP** in the settings, turn on **Claude Code** and run the command it shows.

Claude Code can view requests, create mocks, and turn mocks on and off. Peekwire does not ask you
first. New mocks go into the **Claude** group, where you can turn them all off at once. Claude Code
cannot change paused requests. If it should not change mocks either, turn on
**Limit Claude Code to reading** on the same page.

- **Who can connect:** only programs on your Mac that have the token from the command. The server
  listens on `127.0.0.1:9193`. It stays on until you turn it off, even after you reopen Peekwire.
- **What is sent to Anthropic:** everything that Claude Code reads. Peekwire hides JSON Web Tokens,
  and cookies, passwords and tokens that it recognizes by name. Do not connect Claude Code while you
  record data that must stay on your Mac.

## Settings

Press `⌘,` or click the gear in the toolbar.

<img src="docs/screenshots/settings.png" alt="The connections in the settings" width="600">

- **General:** choose a light or dark look, and open Peekwire at login. Opening at login does not work
  with `cargo run`.
- **Shortcuts:** see all shortcuts, and change the one that starts and stops recording from any app.
- **Connections:** connect simulators, emulators and Mac apps, and see which Mac apps Peekwire reads
  HTTPS from.
- **MCP:** connect Claude Code, or limit it to reading.
- **Certificate:** show the certificate in Finder, or stop trusting it.
- **Ports:** change the ports of the proxy and the MCP server. Quit and reopen Peekwire to use them.
  After you change the MCP port, run `claude mcp remove peekwire`, then the new command.
- **Limits:** choose how many requests to keep, and how much memory their bodies can use.
- **Feedback:** report a problem or share an idea on GitHub.
- **About:** see the version, updates, release notes, source code and licenses.

## Sessions

Peekwire does not keep requests after you quit. To keep them, press ⌘S to save them to a file. Press
⌘O to open the file and add its requests to the list. The file does not include hidden apps and
domains.

The file is an HTTP Archive (HAR), a format that browsers and other proxies also use. It includes
passwords and tokens, so be careful who you share it with.

## Shortcuts

You can find these and all other actions in the menu bar.

| Keys | |
|---|---|
| ⌘P | Find requests, commands, devices, apps, domains, mocks, scenarios, breakpoints, slowdowns and reroutes |
| ⌘F | Search the list or the open body |
| ⌘R | Start or stop recording |
| ⌃⌥⌘R | Start or stop recording from any app. You can change it in the settings |
| ⌘K | Clear the list |
| ⌘S | Save the session, or the changes in the open dialog |
| ⌘O | Open a session |
| ⌘, | Settings |

## Limits

- **Certificate pinning:** some apps only trust their own certificates. They cannot connect while
  Peekwire reads their HTTPS, and the list shows their connections as **Rejected**.
- **HTTPS:** mocks and reroutes for HTTPS addresses only work if Peekwire reads HTTPS from the app.
- **WebSockets:** mocks, breakpoints and slowdowns do not work with them. Peekwire keeps the last
  10,000 messages of each WebSocket, and does not record messages over 1 MB.
- **Large bodies:** Peekwire does not record bodies over 10 MB. The app still receives them.
- **Memory:** Peekwire keeps up to 100,000 requests and 500 MB of bodies, then removes the oldest
  ones. You can change both limits in the settings.
- **Slowdowns:** they do not limit uploads.
- **JSON Web Tokens:** Peekwire does not check their signatures.
- **System services:** Peekwire does not show processes of other users, such as system services.
- **Company networks:** Peekwire connects to servers directly. If your network only works through
  its own proxy, the Mac has no internet while Peekwire is connected.

## What it changes on your Mac

- **Proxy settings:** Peekwire changes them while something is connected and restores them afterwards,
  even after a crash. If you or a VPN changed them in the meantime, Peekwire leaves them as they are.
- **Files:** Peekwire saves its data in `~/Library/Application Support/peekwire`. This includes your
  settings, pins, mocks and other rules, the certificate, the token for Claude Code, and the number of
  days you used Peekwire. Downloaded updates are in `~/Library/Caches/com.ihsanakbay.peekwire`.
- **Certificate:** Peekwire creates it on your Mac, only for you. Never share `peekwire-ca-key.pem`.
  Anyone who has this file can read HTTPS traffic from devices that trust the certificate. To stop
  trusting it, choose **Stop Trusting…** in the settings. To delete it, use Keychain Access.
- **Simulators and emulators:** the certificate stays on them after you disconnect. To remove it,
  erase the simulator or emulator.

### Remove Peekwire

1. In the settings, turn off **Open at login** and choose **Stop Trusting…**. Then press
   **Disconnect** and quit Peekwire.
2. Delete **Peekwire CA** in Keychain Access.
3. Run `claude mcp remove peekwire` if you connected Claude Code.
4. Delete the app, `~/Library/Application Support/peekwire` and
   `~/Library/Caches/com.ihsanakbay.peekwire`.
5. Erase the simulators and emulators that you connected. This is optional: the certificate on them is
   useless without the key you just deleted.

## Contribute

Found a bug or have an idea? [Open an issue](https://github.com/ihsanakbay/peekwire/issues). Small
fixes are welcome as pull requests. For anything bigger, open an issue first so we can talk about it.
Report security problems privately, as [SECURITY.md](SECURITY.md) explains.

GitHub runs the tests for every pull request. To run the checks yourself:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all --check
```

| Folder in `crates` | |
|---|---|
| `peekwire-engine/src/proxy` | The intercepting proxy, mocks, breakpoints, slowdowns and reroutes. |
| `peekwire-engine/src/simulator` | Connects simulators, emulators and the Mac, and restores their settings. |
| `peekwire-app/src/claude` | The MCP server for Claude Code. |
| `peekwire-app/src/exchanges` | The recorded requests and their formats. |
| `peekwire-app/src/saved` | The data that Peekwire saves. |
| `peekwire-app/src/ui` | The interface. Its state is in `src/app.rs`. |
| `peekwire-cli` | The proxy without a window. |

The engine does not depend on Rune or the interface. It only sends events.

Rune is not stable yet, so Peekwire uses one fixed commit of it. To update Rune, change all four `rev`
lines in `crates/peekwire-app/Cargo.toml` and the one in [As an app](#as-an-app).

## License

[MIT](LICENSE). The packages that Peekwire uses have their own licenses.
