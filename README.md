<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Relay illustration showing a folder transfer between two PCs on the same network"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Relay</h1>
<p align="center">Send files straight from one Windows PC to another. Both people see the offer before the files move.</p>
<p align="center"><a href="https://github.com/rusty-win-tools/Relay/releases/latest">Windows downloads</a> &middot; <a href="#send-your-first-folder">First transfer</a> &middot; <a href="#connections-and-privacy">Privacy</a> &middot; <a href="#build-from-source">Build</a></p>

Relay is a native Rust file transfer app for Windows 10 and 11. Both computers
need a local IPv4 connection. The files go directly between them, without an
account, cloud storage or an always-running service.

## Get Relay

Sign in with repository access and choose the ZIP for **each PC**:
[Intel or AMD (x64)](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-x64.zip)
or [Windows on Arm (ARM64)](https://github.com/rusty-win-tools/Relay/releases/latest/download/Relay-windows-arm64.zip).
The sender and receiver can use different architectures. Extract and run
`Relay.exe` on both. The [latest release](https://github.com/rusty-win-tools/Relay/releases/latest)
also includes standalone executables and `SHA256SUMS.txt`.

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

After approval, Relay streams 256 KiB blocks, checks each file against its
SHA-256 digest and makes the new folder available only after verification.
Receipts stay in memory for this session. Cancelling stops the job; interrupted
transfers do not resume. If a final receipt is lost, check the destination
before sending again.

## Transfer limits

| Per offer | Limit |
| --- | --- |
| Regular files | 2,048 |
| Total size | 2 TiB |
| Relative path | 32 components, 240 UTF-16 code units per name and 768 in total |
| File list | 2 MiB of metadata |

Empty folders, alternate streams, links and online-only files are not transferred.
Resolve conflicting names or unsupported Windows paths before sending.

## Build from source

Install [stable Rust](https://rustup.rs) with rustfmt and Clippy, Visual Studio
C++ desktop tools and the Windows SDK. Install LLVM with `clang-cl` for ARM64.
For x64 the locked TLS dependency supports prebuilt NASM objects. Keep CMake
and NASM available if building its assembly from source.

Run `.\release.ps1` in PowerShell. It checks formatting, runs the loopback
tests and Clippy, and verifies `dist\Relay-windows-<arch>.zip`. To cross-build,
install the matching Rust target and MSVC libraries and use `-Architecture arm64`
or `-Architecture x64`. Cross-builds compile tests without executing them.
GitHub Actions checks pull requests and `main` on both native architectures.
Passing `main` builds publish a versioned GitHub Release.
[Microsoft Store packaging and submission](https://github.com/rusty-win-tools/Relay/blob/main/store/README.md)
use the same verified binaries.
