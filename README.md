<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Relay illustration showing a folder transfer between two PCs on the same network"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Relay</h1>
<p align="center">Send files straight from one Windows PC to another. Both people see the offer before the files move.</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#send-your-first-folder">Send your first folder</a> &middot; <a href="#resume-after-a-disconnect">Resume after a disconnect</a> &middot; <a href="#connections-and-privacy">Privacy</a> &middot; <a href="#build-from-source">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Relay/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Relay is a native Rust file transfer app for Windows 10 and 11. Both computers
need a local IPv4 connection. The files go directly between them, without an
account, cloud storage or an always-running service.

## Windows downloads

Sign in to GitHub with access to this repository. Check **Settings > System > About > System type** if you're unsure which file to use.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Relay** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the ZIP to a folder and run `Relay.exe`. No setup is required.

The [latest release](https://github.com/rusty-win-tools/Relay/releases/latest) includes standalone executables and checksums.
To check a download, compare its `Get-FileHash` result in PowerShell with the entry for that filename in `SHA256SUMS.txt`.

Run Relay on **both PCs**. The sender and receiver can use different architectures.

## Send your first folder

1. **On the receiving PC**, open **Receive**, click **Choose folder** and select
   the local IPv4 address for the network both PCs share. Choose **Create
   invitation**. It lasts five minutes or one connection, whichever comes first.
2. **On the sending PC**, drop a folder onto **Send** or use **Add files** and
   **Add folder**. Enter `address:port` in the first box and the invitation code
   in the second. Choose **Review offer**, check the list and select **Send offer**.
3. **Compare the second code on both screens.** The receiving PC now shows
   names and sizes. Only choose **Match and accept** if the codes and the
   expected files match. Decline or wait two minutes to let the offer expire.
4. **Open Activity** to see the verified receipt. On the receiver, **Open folder**
   takes you straight to the new `Relay-...` directory. Existing files are not
   overwritten.

**Trying it on one PC?** Open two instances. On the receiver, select `127.0.0.1`
(**This PC only**). On the sender, enter the displayed address, port and code.

## Resume after a disconnect

1. **Before the first transfer**, select **Keep and resume interrupted
   transfers** on Receive (off by default). Leave **Allow the receiver to keep
   and resume interrupted transfers** checked on Send. Use a private local
   destination with room for both the new files and the checkpoints — about
   twice the offer size, plus filesystem overhead.
2. After a disconnect or **Cancel**, choose the **same destination** and turn
   resume back on if you restarted Relay. Create a **new invitation**. On Send,
   keep the queue or add the same files again, enter the new address and code,
   and review the offer. Compare the new second code and accept again. Relay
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

The receiver listens on a temporary TCP port on the selected adapter. To use
**Find nearby**, enable **Announce this invitation to nearby Relay users** before
creating the invitation. Relay broadcasts a protocol marker and port over UDP
45439, never the invitation code. The sender listens for up to four seconds.
If the network blocks broadcasts, enter the displayed address and port manually.
Both computers must still be able to reach one another.

The invitation code identifies the receiver's temporary certificate by a
shortened SHA-256 fingerprint. The sender checks it before sharing the file
list over TLS 1.3. The second code belongs to that connection. Compare it
directly; a familiar device name or address alone does not identify a sender.

Relay negotiates optional resume support through TLS ALPN. Only after approval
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

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## Build from source

Install [stable Rust](https://rustup.rs) with rustfmt and Clippy, Visual Studio
C++ desktop tools and the Windows SDK. Install LLVM with `clang-cl` for ARM64.
For x64 the locked TLS dependency supports prebuilt NASM objects. Keep CMake
and NASM available if building its assembly from source.

Run `cargo test --locked` for isolated fixtures and loopback tests, including
socket disconnects, fresh approvals, corrupted checkpoints and lost receipt
acknowledgements. Run `.\release.ps1` in PowerShell to check formatting, run
tests and Clippy, and verify `dist\Relay-windows-<arch>.zip`. To cross-build,
install the matching Rust target and MSVC libraries and use `-Architecture arm64`
or `-Architecture x64`. Cross-builds compile tests without executing them.
GitHub Actions checks pull requests and `main` on both native architectures.
Passing `main` builds publish a versioned GitHub Release.
[Microsoft Store packaging and submission](https://github.com/rusty-win-tools/Relay/blob/main/store/README.md)
use the same verified binaries.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 8 SDK or newer:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks the packaged executable against the ZIP before writing
the MSI to `dist`.
