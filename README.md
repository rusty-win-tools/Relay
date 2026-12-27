# Relay

A direct file and folder transfer utility for two Windows 10/11 x64 PCs on a private IPv4 network. Run `Relay.exe` on each PC. No account, cloud service, background service or persistent listener is required.

1. On the receiving PC, choose **Receive**, a destination folder, and the private IP address of the adapter connected to your network. Create an invitation. It expires in five minutes or after one connection.
2. On the sender, drop files and folders, or choose them in **Send**. Use **Find nearby** if the receiver enabled announcements; otherwise enter the exact address and port. Type the invitation code shown by the receiver and review the file list.
3. Both PCs show a second, connection-specific code. Compare it and the list before choosing **Match and accept** on the receiver. The offer expires after two minutes.
4. **Activity** shows the verified receipt and opens the new destination folder. Receipts last only for this session. Cancel or close to stop. Interrupted transfers are not resumed.

## Network and file handling

Relay listens only during an invitation, on a random TCP port on the selected adapter. Optional nearby discovery announces only the port and protocol marker on UDP 45439; **Find nearby** listens for four seconds. On isolated Wi-Fi or a network blocking broadcasts, use the manual address. Loopback is available for two instances on one PC.

Each invitation generates an ephemeral TLS certificate. The invitation code is its shortened SHA-256 fingerprint, not a password. The sender checks it before trusting that certificate and sharing the list over TLS 1.3. Both screens derive the comparison code from the established TLS session. Sender approval is manual, not based on the device name or IP.

File contents are streamed in 256 KiB blocks after approval. Each file is checked against the sender's SHA-256 digest. Relay stages the batch in the destination and publishes a new `Relay-...` directory without overwriting existing files. A lost final receipt can mean the folder was already published; check the receiving PC before retrying.

Limits: 2,048 regular files, 32 path components, 2 MiB of metadata, 2 TiB total. Empty folders, alternate streams, links and online-only files are not transferred. Conflicting or unsupported file names must be resolved before sending.

Build with stable Rust MSVC x64, Visual Studio C++ Build Tools, the Windows SDK, CMake and NASM. `.\release.ps1` runs the loopback tests and release checks and verifies `dist\Relay-windows-x64.zip`. All UI source is included.
