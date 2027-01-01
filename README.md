<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Relay illustration showing a folder transfer between two PCs on the same network"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Relay</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Relay/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Relay/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Relay/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Relay/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center">Share files, folders and text directly with another PC, phone or browser.</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#phone-or-browser">Phone or browser</a> &middot; <a href="#send-your-first-folder">Send your first folder</a> &middot; <a href="#resume-after-a-disconnect">Resume after a disconnect</a> &middot; <a href="#connections-and-privacy">Privacy</a> &middot; <a href="#build-from-source">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Relay/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Relay runs on Windows 10 and 11. Use Relay on both PCs or open a one-use
invitation in a modern browser on the same private IPv4 network. Files go
directly between the devices, without an account, cloud storage or a service.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Relay** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Relay.exe`. Keep `rusty-relay-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Relay.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Relay-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Relay/releases/latest/download/SHA256SUMS.txt) from the same release.

## Phone or browser

1. Connect both devices to the same trusted Wi-Fi or LAN. On Windows, open
   **Phone or browser** and select the PC's address on that network. Use
   `127.0.0.1` only to try the link in a browser on the same PC.
2. To **send**, add or drop files or a folder on **Phone or browser**.
   **Review queue** shows the full list, shared with the **Send** page.
   Choose **Send queue**, or paste a note and choose **Send text** to send
   just that note. To **receive**, choose a private local folder and select
   **Receive files**. Confirm to show a QR code in **Activity**.
3. Scan the code on an iPhone, iPad or Android phone, or privately share the
   full link with a browser on a Mac, Linux or Windows PC. No additional
   app is needed. The invitation expires after five minutes or one pairing.
4. Relay generates a **temporary HTTPS certificate** for this invitation.
   If the browser warns about it, compare its entire SHA-256 fingerprint
   with **Activity > Verify the temporary certificate**. If you can't verify
   it or it differs, stop. Don't install a certificate or change trust settings.
5. Choose **Connect**. Compare the new code directly on both screens. On a
   match, share the file list, review the names and sizes and accept the
   transfer. Each review lasts two minutes. Keep both screens open. Cancel
   on either device to stop.
6. In the browser, tap a verified file to save it before closing the tab.
   **Save all as ZIP** keeps folder paths. **Share files** uses the device's
   share sheet where supported; on Apple devices you can choose AirDrop there
   if available. If the browser doesn't offer sharing, save the file and
   use **Share** in Files or Photos. To send an item received via AirDrop
   to Windows, choose it in the browser's **Files or photos** picker.
   **The Windows PC is not a native AirDrop destination.**
   Files received on the PC appear together in a new `Relay-...` folder.

The browser needs JavaScript, TLS 1.3 and Web Crypto. Browser downloads use
temporary browser storage, so PC-to-browser offers are limited to **512 MiB**.
Split larger offers or use Relay on both PCs. Browser uploads read files in
blocks. The browser can send multiple files, a folder where supported, or
text as `Shared text.txt`. Browser transfers do not resume. A receipt confirms
delivery to the browser, not that someone saved a copy on their device.

Only the selected adapter listens, and only while a session is open. No
discovery broadcast is made. The QR and private link contain a one-use
secret. Keep them private. The page clears the URL fragment and exchanges
the secret for an in-memory session tied to the connecting address. A new
invitation uses new keys. Each 1 MiB block is checked with SHA-256; an
incomplete upload is discarded. If the final receipt is lost, check the
destination before retrying.

If a phone can't open the link, check that you chose the PC's Wi-Fi address
and that both devices are on the same private subnet. Guest Wi-Fi or client
isolation can block direct connections. Use a trusted network that permits
device-to-device traffic and start a new invitation after changing networks.

## Send your first folder

For PC-to-PC transfers, run Relay on **both PCs**. They can use different
architectures. In the Windows downloads, choose a folder and an address under
**Receive > List addresses**, then **Share nearby**. On the sending PC, use
**Send > Listen for Relay**, select the PC and choose **Connect to selected**.
Compare the codes before sharing the file list or accepting it in **Activity**.
Each invitation handles one transfer. **Remember folder & display name** saves only
those choices and never starts a listener.

The classic interface also supports persistent discovery:

1. **On the receiving PC**, open **Receive**, check your device name, choose a
   destination and select **Share and receive**. Relay remembers this choice.
   Leave it open on any page. You don't need to create a new invitation after
   each transfer, decline or restart.
2. **On the sending PC**, open **Send**. Nearby PCs appear automatically on
   the rings and in the list. Drop a folder, click the other PC and review
   your files. Or select the PC first and use **Add files** or **Add folder**.
   You can send while hidden.
3. **Choose Connect and compare both screens.** Check the live code directly
   with the other person. If it matches, choose **Codes match - send offer**
   on the sender. No address or code to type. Only now does the receiver see
   the file names and sizes.
4. **Review the incoming offer.** Check the code, file list and destination,
   then choose **Accept files** or **Decline**. A comparison or offer expires
   after two minutes. Each transfer needs a new decision.
5. **Open Activity** to see the verified receipt. On the receiver, **Open folder**
   takes you straight to the new `Relay-...` directory. Existing files are not
   overwritten.

**No device showing up?** Check that both PCs have Relay open on the same
local network, the receiver is visible, and the network allows communication
between clients. The radar shows up to six PCs; scroll the list for more.
The rings show discovery, not physical distance. A **Busy** PC is already
handling a request. Wait for **Ready** and select it again.

**One-time invitation.** For older versions, blocked broadcasts or a single
adapter, choose **Receive**, select a folder and the local IPv4 address, then
**Create invitation**. On the sender, choose **Send > Use invitation** and
enter `address:port` and the code. If the invitation was announced, you can
choose its **Code** row and enter just the code. Choose **Send offer** and
compare the new code on both screens before accepting. An invitation lasts
five minutes or one connection. For a test on one PC, use two instances and
the manual `127.0.0.1` (**This PC only**) address. The radar ignores this PC.

## Resume after a disconnect

1. **Before the first transfer**, select **Keep and resume interrupted
   transfers** on Receive before enabling sharing (off by default). Leave
   **Allow the receiver to keep and resume interrupted data** checked in
   the sender's review. Use a private local
   destination with room for both the new files and the checkpoints — about
   twice the offer size, plus filesystem overhead.
2. After a disconnect or **Cancel**, choose the **same destination** and turn
   resume back on if you restarted Relay. Stop sharing to change settings,
   then enable sharing again. On Send, keep the queue or add the same files,
   select the device again (or use a new one-time invitation), and review the
   offer. Compare the fresh code and accept again. Relay
   never reconnects or approves automatically.
3. Progress and **Activity** show bytes reused and entire files skipped. Relay
   rereads the sources, but sends no file payload for verified matches. Large
   files resume in 4 MiB blocks; an unfinished block must be sent again.
   Different receivers and destinations use their own saved data, not the
   sender's memory of an address or file name.

Both PCs show whether resume was negotiated. If either side disables it or
uses an older Relay, the original one-shot transfer runs without using or
creating checkpoints. If the final receipt is lost, **check the destination
before retrying**. A verified folder may already exist; a retry always saves
to a new folder, never over the old one.

## Connections and privacy

Optional app update checks contact GitHub separately from transfers. The
Windows downloads start hidden. **Listen for Relay** listens for up to one
minute on UDP 45439. **Share nearby** announces on the selected adapter for
one connection or five minutes. **Remember folder & display name** stores
those two values in `%LOCALAPPDATA%\Rusty\Relay.WinUI\receiver.json`;
it never starts a listener. Browser sharing uses the separate one-use
invitation described above and never advertises on the radar.

In the classic interface, the radar listens for Relay announcements on UDP
45439, not for arbitrary devices. It does not scan hosts. Enabling **Share
and receive** opens a temporary TCP port on each eligible private or
link-local IPv4 adapter, including eligible virtual adapters. Relay refreshes
the list when networks change. It broadcasts the chosen display name,
availability, protocol, port and public certificate fingerprint on those
networks. Nearby PCs can also see your local address. No private key,
invitation code, destination or file list is broadcast. A hidden sender uses
the generic name `Windows PC` when connecting.

In that interface the name and receive folder are stored in `%LOCALAPPDATA%\Relay\nearby.json`.
**Stop sharing** closes nearby listeners and removes that preference.
Closing the app stops networking; it does not install a service or start
Relay with Windows. A PC that stops announcing drops off the radar after
about six seconds. Only one transfer runs at a time. No approval is saved.
Only the first Relay window handles nearby requests. Additional windows
can still use one-time invitations. If the saved folder is unavailable on
startup, Relay stays hidden. Choose a new folder or **Forget settings**.

Nearby mode checks the full SHA-256 fingerprint from the selected announcement
against the certificate used for TLS 1.3. This binds the connection to that
selection, **not** to a trusted person: announcements and names are unverified.
Compare the connection-specific code on both screens before sending the
offer and before accepting it. Cancel if the codes differ. A fresh certificate
is created each time sharing is enabled or the app restarts.

Manual invitations use a separate temporary certificate. The invitation code
is its shortened SHA-256 fingerprint, which the sender checks before sharing
the file list over TLS. Optional one-time announcements send only a protocol
marker and port. Both PCs must still be able to reach one another.

PC-to-PC Relay negotiates optional resume support through TLS ALPN. Only after approval
does the sender provide block SHA-256 digests over TLS. The receiver checks
the relative path, size and block position, rehashes saved bytes and replies
whether each matching block is available. It never sends local file contents
or a list of checkpoints. Missing, changed or damaged blocks are requested
again. In either mode, payload moves in 256 KiB chunks and the receiver checks
each whole file's SHA-256 digest before publishing the new folder.

Receipts stay in memory for this session. Resume stores **unencrypted file
data** in the receiver's `.relay-resume-v1` subfolder, not credentials,
invitation codes or sender paths. Relay excludes this folder from sends.
Treat it like the files themselves. Used checkpoints are removed after
publication and receipt acknowledgement. Abandoned, conflicting or damaged
entries may remain. Use **Receive → Open resume folder** to review them.
Only one resumable transfer can use a destination at a time. To discard
all saved progress there, remove the entire `.relay-resume-v1` folder in
Explorer when no transfer is running. If the folder is blocked, unrecognized
or occupied by an unrelated file, choose another destination or turn off
resume; Relay won't overwrite it.

## Transfer limits

| Per offer | Limit |
| --- | --- |
| Regular files | 2,048 |
| Total size | 2 TiB |
| Relative path | 32 components, 240 UTF-16 code units per name and 768 in total |
| File list | 2 MiB of metadata |

Empty folders, alternate streams, links and online-only files are not transferred.
Resolve conflicting names or unsupported Windows paths before sending.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Relay.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyRelay.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Relay.exe` in the build output. Keep `rusty-relay-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build from source

Install [stable Rust](https://rustup.rs) with rustfmt and Clippy, Visual Studio
C++ desktop tools and the Windows SDK. Install LLVM with `clang-cl` for ARM64.
For x64 the locked TLS dependency supports prebuilt NASM objects. Keep CMake
and NASM available if building its assembly from source.

Run `cargo test --locked` for isolated fixtures and loopback tests, including
discovery, saved visibility, certificate changes, fresh approvals, socket
disconnects, corrupted checkpoints and lost receipt
acknowledgements. Run `.\release.ps1` in PowerShell to check formatting, run
tests and Clippy, and verify `dist\Relay-windows-<arch>.zip`. To cross-build,
install the matching Rust target and MSVC libraries and use `-Architecture arm64`
or `-Architecture x64`. Cross-builds compile tests without executing them.
The GitHub Actions workflow targets both native architectures. Its release
job requires a pull request merged at the tip of `main` and passing checks.
[Microsoft Store packaging and submission](https://github.com/rusty-win-tools/Relay/blob/main/store/README.md)
are paused.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
