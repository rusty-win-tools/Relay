using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.Storage.Pickers;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly DispatcherTimer relayTimer = new() { Interval = TimeSpan.FromMilliseconds(500) };

    partial void OnPreviewClosed() => relayTimer.Stop();

    private static StackPanel RelayStack(params UIElement[] children)
    {
        var pane = new StackPanel { Spacing = 10 };
        foreach (var child in children) pane.Children.Add(child);
        return pane;
    }

    private static StackPanel RelayRow(params UIElement[] children)
    {
        var row = RelayStack(children);
        row.Orientation = Orientation.Horizontal;
        return row;
    }

    private static TextBlock RelayText(string text = "") => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true,
    };

    private sealed class ManifestList
    {
        private readonly ListView rows = new() { MaxHeight = 215, SelectionMode = ListViewSelectionMode.Single };
        private readonly TextBox filter = new() { PlaceholderText = "Find a file in this list", MaxLength = 255 };
        private readonly TextBlock count = Caption("");
        private readonly TextBlock detail = RelayText();
        private string[] source = [];
        private int[] visible = [];

        internal StackPanel Panel { get; }
        internal int Count => source.Length;
        internal int Selected => rows.SelectedIndex >= 0 && rows.SelectedIndex < visible.Length
            ? visible[rows.SelectedIndex] : -1;

        internal ManifestList(string label)
        {
            AutomationProperties.SetName(rows, label);
            AutomationProperties.SetName(filter, $"Filter {label}");
            rows.SelectionChanged += (_, _) => detail.Text = rows.SelectedItem as string ?? "";
            filter.TextChanged += (_, _) => Filter();
            Panel = RelayStack(filter, count, rows, detail);
            Panel.Visibility = Visibility.Collapsed;
        }

        internal void Load(JsonElement files = default)
        {
            source = files.ValueKind == JsonValueKind.Array ? DescribeFiles(files) : [];
            filter.Text = "";
            Filter();
            Panel.Visibility = ShowIf(source.Length > 0);
        }

        private void Filter()
        {
            string query = filter.Text.Trim();
            visible = Enumerable.Range(0, source.Length)
                .Where(i => source[i].Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();
            rows.ItemsSource = visible.Select(i => source[i]).ToArray();
            detail.Text = "";
            count.Text = $"{visible.Length:N0} of {source.Length:N0} shown · Filtering does not change the offer.";
        }
    }

    private static string Size(double bytes)
    {
        string[] names = ["B", "KiB", "MiB", "GiB", "TiB"];
        int unit = 0;
        while (bytes >= 1024 && unit < names.Length - 1) { bytes /= 1024; unit++; }
        return $"{bytes:N1} {names[unit]}";
    }

    private static string Label(JsonElement value, string name) => value.GetProperty(name).GetString() ?? "";
    private static long Number(JsonElement value, string name) => value.GetProperty(name).GetInt64();

    private static string[] DescribeFiles(JsonElement items) => items.EnumerateArray()
        .Select(file => $"{Size(Number(file, "bytes"))}    ·    {Label(file, "name")}").ToArray();

    private static async Task ShowRelayFolder(string location)
    {
        if (!await Windows.System.Launcher.LaunchFolderAsync(await StorageFolder.GetFolderFromPathAsync(location)))
            throw new InvalidOperationException("Windows could not open this folder.");
    }

    private void BuildPages()
    {
        var queue = new ManifestList("Files to offer");
        var summary = Heading("Reading the queue…");
        var busy = new ProgressBar { IsIndeterminate = true, Visibility = Visibility.Collapsed };
        var address = new TextBox { Header = "Receiver address and port", PlaceholderText = "IPv4:port", MaxLength = 32 };
        var code = new PasswordBox { Header = "One-time invitation code", PlaceholderText = "Four groups of four characters", MaxLength = 32 };
        var allowResume = new CheckBox { Content = "Allow the receiver to keep interrupted data and resume later" };
        var devices = new ComboBox { Header = "Nearby PCs", PlaceholderText = "Select a Relay announcement", HorizontalAlignment = HorizontalAlignment.Stretch };
        var radarStatus = Caption("Hidden. Listen only when you want to connect.");
        var adapter = new ComboBox { Header = "Local IPv4 interface", PlaceholderText = "List addresses, then select one", MinWidth = 250 };
        var destination = RelayText("Choose a private folder. Received files go into a new Relay folder.");
        var savedLabel = RelayText("No destination saved.");
        var savedButtons = RelayRow();
        var name = new TextBox { Header = "Name for nearby sharing only", Text = "Windows PC", MaxLength = 32 };
        var keep = new CheckBox { Content = "Keep and resume interrupted transfers in this folder" };
        var status = Heading("No transfer in progress");
        var details = RelayText("Start a transfer from Send or Receive.");
        var compare = RelayText();
        compare.FontSize = 28;
        var countdown = Caption("");
        var progress = new ProgressBar { Maximum = 100, Visibility = Visibility.Collapsed };
        var incoming = new ManifestList("Incoming files for review");
        var receipts = RelayStack();
        var interrupted = new CheckBox { Content = "Interrupted only" };
        var activity = new ScrollViewer();
        var sending = new StackPanel { Spacing = 14 };
        var receiving = new StackPanel { Spacing = 14 };
        var activeHint = Caption("");
        var receiveHint = Caption("");
        string? folder = null;
        int count = 0;
        long version = -1, current = 0, seen = 0;
        bool active = false, listening = false, polling = false, preparing = false, starting = false, saving = false;
        JsonElement? savedReceiver = null;
        string kind = "", deviceSignature = "";
        JsonElement[] peers = [];
        CanClosePreviewAsync = async () =>
        {
            if (starting || saving) return false;
            if (!active && count == 0) return true;
            return await ConfirmAsync(active ? "Stop this transfer?" : "Discard this queue?",
                "Closing Relay cancels active requests and clears queued file names and receipts. Files and any retained resume data stay on disk.", "Close Relay");
        };

        void DisplayReceiver(JsonElement data)
        {
            savedReceiver = data.ValueKind == JsonValueKind.Object ? data : null;
            savedButtons.Visibility = ShowIf(savedReceiver.HasValue);
            savedLabel.Text = savedReceiver is { } saved ? $"{Label(saved, "name")}   ·   {Label(saved, "folder")}" : "No destination saved.";
        }

        async Task LoadReceiver() => DisplayReceiver(await CallAsync(new { op = "receiver" }));

        async Task SaveReceiver(bool save)
        {
            if (save && folder == null) throw new InvalidOperationException("Choose a folder first.");
            var receiver = new { folder, name = name.Text.Trim() };
            var previous = savedReceiver;
            if (!await ConfirmAsync(save ? "Remember this receiver?" : "Forget this receiver?",
                save ? $"Save {receiver.name} and {folder} in this PC’s preview profile as plain text. Sharing, invitations, adapters and resume choices are not saved."
                    : "Only the saved location and name will be removed. Received files and resume data stay on disk.",
                save ? "Remember" : "Forget")) return;
            saving = true;
            try { DisplayReceiver(await CallAsync(new { op = "receiver", save, receiver, previous, confirmed = true })); }
            finally { saving = false; }
        }

        Task UseFolder(string location)
        {
            if (active || starting) throw new InvalidOperationException("Finish the current operation first.");
            destination.Text = folder = location;
            keep.IsChecked = false;
            adapter.SelectedIndex = -1;
            return Task.CompletedTask;
        }

        async Task ReadQueue()
        {
            var saved = await CallAsync(new { op = "queue" });
            version = Number(saved, "version");
            queue.Load(saved.GetProperty("items"));
            count = queue.Count;
            summary.Text = count == 0 ? "Choose files to send" : $"{count:N0} files   ·   {Size(Number(saved, "total"))}";
        }

        async Task ReadReceipts()
        {
            var saved = await CallAsync(new { op = "history" });
            receipts.Children.Clear();
            foreach (var entry in saved.EnumerateArray())
            {
                string time = DateTimeOffset.FromUnixTimeSeconds(Number(entry, "time")).ToLocalTime().ToString("g");
                string target = Label(entry, "folder");
                if (!entry.GetProperty("ok").GetBoolean())
                {
                    string state = entry.GetProperty("cancelled").GetBoolean() ? "Cancelled" : "Stopped";
                    var note = RelayStack(Heading($"{(target.Length == 0 ? "Send" : "Receive")} · {state}"), Caption(time));
                    if (entry.TryGetProperty("done", out var transferred))
                        note.Children.Add(RelayText($"Last progress: {Size(transferred.GetInt64())} of {Size(Number(entry, "total"))}. Check the destination before retrying."));
                    if (entry.GetProperty("resumable").GetBoolean())
                        note.Children.Add(RelayText("Resume was negotiated. Use the same files and destination, opt in on both PCs and approve the new offer."));
                    if (target.Length > 0) note.Children.Add(RelayText(target));
                    note.Children.Add(ActionButton(target.Length > 0 ? "Review destination" : "Review current queue", async () =>
                    {
                        if (active || starting) throw new InvalidOperationException("Finish the current operation first.");
                        if (target.Length > 0) await UseFolder(target);
                        else { code.Password = address.Text = ""; devices.SelectedIndex = -1; allowResume.IsChecked = false; }
                        GoTo(target.Length > 0 ? 1 : 0);
                        Notify("Review before trying again. No connection has been started.");
                    }));
                    receipts.Children.Add(Card(note));
                    continue;
                }
                if (interrupted.IsChecked == true) continue;
                string location = Label(entry, "saved");
                string direction = location.Length == 0 ? "Sent to" : "Received from";
                var pane = RelayStack(Heading($"{direction} {Label(entry, "peer")}"), Caption($"{time}   ·   Verified"),
                    RelayText($"{Number(entry, "count"):N0} files   ·   {Size(Number(entry, "total"))}   ·   {entry.GetProperty("seconds").GetDouble():N1} seconds"));
                if (entry.GetProperty("reused").ValueKind == JsonValueKind.Number)
                    pane.Children.Add(Caption($"Reused {Size(Number(entry, "reused"))} · skipped {Number(entry, "skipped")} whole files · {Size(Number(entry, "total") - Number(entry, "reused"))} transferred"));
                if (entry.GetProperty("cleanup").GetBoolean())
                    pane.Children.Add(RelayText("Some resume data may remain in .relay-resume-v1. Check before retrying."));
                if (location.Length > 0)
                {
                    pane.Children.Add(RelayText(location));
                    pane.Children.Add(ActionButton("Open received folder", () => ShowRelayFolder(location)));
                }
                receipts.Children.Add(Card(pane));
            }
            if (receipts.Children.Count == 0) receipts.Children.Add(Caption("No matching transfers this session."));
        }

        async Task Decide(bool accept)
        {
            var id = current;
            var comparison = compare.Text;
            bool offer = kind == "compare";
            if (accept && !offer && (kind != "review" || incoming.Count == 0))
                throw new InvalidOperationException("Review the complete incoming offer first.");
            if (accept && !await ConfirmAsync("Do both screens show the same code?",
                $"Confirm {comparison} directly with the other person.\n" +
                (offer ? $"{summary.Text}\nOnly names and sizes are sent until they accept." : $"{details.Text}\nOnly accept files you expected from this sender.") +
                "\nThis includes every file, even those hidden by a filter.",
                offer ? "Codes match — send offer" : "Codes match — receive files")) return;
            await CallAsync(new { op = "decide", id, compare = comparison, accept });
        }

        var approve = ActionButton("Accept files", () => Decide(true), true);
        var decline = ActionButton("Decline", () => Decide(false));
        var decisions = RelayRow(approve, decline);
        decisions.Visibility = Visibility.Collapsed;
        var cancel = ActionButton("Stop transfer", async () => { await CallAsync(new { op = "cancel", id = current }); });
        cancel.Visibility = Visibility.Collapsed;
        var listen = ActionButton("Listen for Relay", async () =>
        {
            bool enabled = !listening;
            await CallAsync(new { op = "listen", enabled });
            listening = enabled;
            relayTimer.Start();
        });

        void ClearPeers()
        {
            listening = false;
            peers = [];
            deviceSignature = "";
            devices.ItemsSource = null;
            listen.Content = "Listen for Relay";
            radarStatus.Text = "Hidden. Listen only when you want to connect.";
        }

        async Task ReadPeers()
        {
            if (!listening) { ClearPeers(); return; }
            var snapshot = await CallAsync(new { op = "nearby" });
            if (snapshot.ValueKind == JsonValueKind.Null || !listening) { ClearPeers(); return; }
            listen.Content = "Stop listening";
            var found = snapshot.GetProperty("devices");
            radarStatus.Text = $"Listening for announcements · {Number(snapshot, "seconds")}s left · {found.GetArrayLength()} nearby";
            if (deviceSignature == found.GetRawText()) return;
            deviceSignature = found.GetRawText();
            var selectedId = devices.SelectedIndex is int i && i >= 0 && i < peers.Length ? Label(peers[i], "id") : null;
            peers = found.EnumerateArray().ToArray();
            devices.ItemsSource = peers.Select(peer =>
                $"{Label(peer, "name")}   ·   {Label(peer, "address")}   ·   {(peer.GetProperty("busy").GetBoolean() ? "Busy" : "Ready")}").ToArray();
            devices.SelectedIndex = Array.FindIndex(peers, peer => Label(peer, "id") == selectedId);
        }

        void Display(JsonElement task)
        {
            var id = Number(task, "id");
            string phase = Label(task, "kind");
            if (current != id || phase != kind)
            {
                current = id;
                kind = phase;
                compare.Text = countdown.Text = "";
                incoming.Load();
                decisions.Visibility = progress.Visibility = Visibility.Collapsed;
                if (phase is "review" or "compare") activity.ChangeView(null, 0, null);
            }
            cancel.Visibility = Visibility.Visible;
            if (task.TryGetProperty("code", out var value)) compare.Text = value.GetString();
            if (task.TryGetProperty("seconds", out var time)) countdown.Text = $"Expires in {time.GetInt64()} seconds";
            var target = Label(task, "destination");
            var resume = task.TryGetProperty("resume", out var allowed) && allowed.GetBoolean() ? "Resume enabled." : "Resume off.";
            switch (phase)
            {
                case "invitation":
                case "sharing":
                    status.Text = phase == "sharing" ? "Visible nearby as" : "One-time invitation";
                    details.Text = (phase == "sharing" ? "Select this name from the sender’s nearby list." :
                        "Give the sender this code and address privately.") + $"\n{Label(task, "endpoint")}\nSave to: {target}";
                    break;
                case "checking":
                case "compare":
                    status.Text = "Compare both screens";
                    details.Text = $"{Label(task, "name")}   ·   {Label(task, "peer")}\nA name alone does not verify a person. " +
                        (phase == "compare" ? "Match the code before sharing names and sizes." : "Wait for the offer. Stop if codes differ.");
                    break;
                case "waiting":
                    status.Text = "Waiting for the receiver";
                    details.Text = "Compare this new code before they accept. Stop if it differs. " + resume;
                    break;
                case "review":
                    status.Text = "Check the code and incoming files";
                    if (task.TryGetProperty("items", out var files))
                    {
                        incoming.Load(files);
                        seen = id;
                    }
                    details.Text = $"{Label(task, "name")} {Label(task, "peer")}   ·   {incoming.Count:N0} files   ·   {Size(Number(task, "total"))}\nSave to: {target}\n{resume}";
                    break;
                case "progress":
                    status.Text = $"Transferring file {Number(task, "index")} of {Number(task, "count")}";
                    long done = Number(task, "done"), total = Number(task, "total");
                    progress.Value = 100.0 * done / Math.Max(1, total);
                    progress.Visibility = Visibility.Visible;
                    details.Text = $"{Label(task, "file")}\n{Size(done)} of {Size(total)}  ·  {Size(task.GetProperty("rate").GetDouble())}/s";
                    if (task.GetProperty("reused").ValueKind == JsonValueKind.Number)
                        details.Text += $"  ·  {Size(Number(task, "reused"))} reused  ·  {Number(task, "skipped"):N0} whole files skipped";
                    break;
                default:
                    status.Text = Label(task, "label");
                    details.Text = target;
                    break;
            }
            approve.Content = phase == "compare" ? "Codes match — send offer" : "Accept files";
            decisions.Visibility = phase is "review" or "compare" && !task.GetProperty("decided").GetBoolean()
                ? Visibility.Visible : Visibility.Collapsed;
            activeHint.Text = receiveHint.Text = $"{status.Text}   ·   Open Activity for details or to stop.";
        }

        async Task Tick()
        {
            if (polling) return;
            polling = true;
            try
            {
                if (!active)
                {
                    await ReadPeers();
                    if (!listening && !active) relayTimer.Stop();
                    return;
                }
                var snapshot = await CallAsync(new { op = "poll", seen });
                var task = snapshot.GetProperty("task");
                if (task.ValueKind != JsonValueKind.Null) { Display(task); return; }
                relayTimer.Stop();
                active = false;
                sending.IsHitTestVisible = receiving.IsHitTestVisible = true;
                sending.Opacity = receiving.Opacity = 1;
                activeHint.Text = receiveHint.Text = compare.Text = countdown.Text = "";
                decisions.Visibility = cancel.Visibility = progress.Visibility = busy.Visibility = Visibility.Collapsed;
                incoming.Load();
                var result = snapshot.GetProperty("result");
                bool success = result.ValueKind == JsonValueKind.Object && result.GetProperty("ok").GetBoolean();
                status.Text = success ? (preparing ? "Queue ready" : "Verified") : "Transfer stopped";
                details.Text = result.ValueKind == JsonValueKind.Object ? Label(result, "message") :
                    "Relay restarted. Check the destination before retrying.";
                Notify(details.Text, success ? InfoBarSeverity.Success : InfoBarSeverity.Warning);
                if (Number(snapshot, "version") != version) await ReadQueue();
                await ReadReceipts();
            }
            finally { polling = false; }
        }

        relayTimer.Tick += async (_, _) => await GuardAsync(Tick);

        async Task Begin(object command, bool adding = false)
        {
            if (starting) return;
            if (active) { GoTo(2); return; }
            starting = true;
            try { await CallAsync(command); }
            finally { starting = false; }
            ClearPeers();
            seen = 0;
            active = true;
            preparing = adding;
            sending.IsHitTestVisible = receiving.IsHitTestVisible = false;
            sending.Opacity = receiving.Opacity = 0.65;
            activeHint.Text = receiveHint.Text = "Preparing…   ·   Open Activity for details or to stop.";
            if (adding) busy.Visibility = Visibility.Visible;
            else { code.Password = ""; GoTo(2); }
            relayTimer.Start();
            await Tick();
        }

        async Task QueueInputs(string[] paths, bool handoff = false)
        {
            if (active || starting) throw new InvalidOperationException("Finish the current operation before adding inputs.");
            if (paths.Length == 0) return;
            GoTo(0);
            await Begin(new { op = "add", paths, handoff }, true);
        }

        ReceivePathsAsync = paths => QueueInputs(paths, true);
        async Task AddFiles()
        {
            var picker = new FileOpenPicker();
            WinRT.Interop.InitializeWithWindow.Initialize(picker, Hwnd);
            picker.FileTypeFilter.Add("*");
            var files = await picker.PickMultipleFilesAsync();
            if (files != null) await QueueInputs(files.Select(file => file.Path).ToArray());
        }

        sending.AllowDrop = true;
        sending.DragOver += (_, args) =>
        {
            if (!active && !starting && args.DataView.Contains(StandardDataFormats.StorageItems))
                args.AcceptedOperation = DataPackageOperation.Copy;
        };
        sending.Drop += async (_, args) =>
        {
            args.Handled = true;
            if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            await GuardAsync(async () => await QueueInputs((await args.DataView.GetStorageItemsAsync()).Select(i => i.Path).ToArray()));
        };

        async Task Send(bool nearby)
        {
            if (count == 0) throw new InvalidOperationException("Add files to the queue first.");
            string? device = null;
            string target = address.Text.Trim();
            if (nearby)
            {
                if (devices.SelectedIndex < 0) throw new InvalidOperationException("Listen for Relay, then select a nearby PC.");
                var peer = peers[devices.SelectedIndex];
                if (peer.GetProperty("busy").GetBoolean()) throw new InvalidOperationException("This PC is busy.");
                if (peer.GetProperty("invitation").GetBoolean())
                {
                    address.Text = Label(peer, "address");
                    code.Focus(FocusState.Programmatic);
                    Notify("Enter the receiver’s invitation code below, then choose Send offer.");
                    return;
                }
                target = $"{Label(peer, "name")} ({Label(peer, "address")})";
                device = Label(peer, "id");
            }
            var request = new { op = "send", version, address = target, code = code.Password, device, resume = allowResume.IsChecked == true, confirmed = true };
            if (await ConfirmAsync($"Share with {target}?", summary.Text + "\n" +
                (nearby ? "First compare the live code on both PCs." : "After verifying the invitation, Relay shares names and sizes for review.") +
                "\nThe entire queue is included, even if filtered." +
                (request.resume ? "\nThe receiver may keep interrupted file data." : ""), nearby ? "Connect" : "Send offer"))
                await Begin(request);
        }

        async Task Receive(bool nearby)
        {
            if (folder == null || adapter.SelectedItem is not string ip)
                throw new InvalidOperationException("Choose a destination and an IPv4 interface first.");
            var request = new { op = "receive", path = folder, ip, resume = keep.IsChecked == true, name = nearby ? name.Text : null, confirmed = true };
            string detail = nearby ? $"Announce {name.Text} and a public certificate fingerprint on {ip}." :
                $"Listen on {ip} for one private invitation. No announcement is sent.";
            if (await ConfirmAsync("Receive one offer?", detail + $"\nExpires in five minutes. Review before saving to {folder}." +
                (request.resume ? "\nInterrupted data stays unencrypted in .relay-resume-v1 until resumed or removed." : ""),
                nearby ? "Share nearby" : "Create invitation")) await Begin(request);
        }

        sending.Children.Add(Card(RelayStack(summary, busy,
            RelayRow(ActionButton("Add files", AddFiles, true), ActionButton("Add folder", async () =>
            {
                if (await OpenFolderAsync() is { } path) await QueueInputs([path]);
            })),
            Caption("Drop files or folders here. Review up to 2,048 regular files before connecting."), queue.Panel,
            RelayRow(ActionButton("Remove selected", async () =>
            {
                if (queue.Selected < 0) throw new InvalidOperationException("Select a file to remove.");
                await CallAsync(new { op = "remove", version, index = queue.Selected });
                await ReadQueue();
            }), ActionButton("Clear queue", async () =>
            {
                if (count == 0 || !await ConfirmAsync("Clear the queue?", "This removes the selected inputs from Relay, not your files.", "Clear")) return;
                await CallAsync(new { op = "clear", version });
                await ReadQueue();
            })), allowResume)));
        sending.Children.Add(Card(RelayStack(Heading("Nearby"), radarStatus, devices,
            RelayRow(listen, ActionButton("Connect to selected", () => Send(true))))));
        sending.Children.Add(Card(RelayStack(Heading("Use an invitation"), address, code,
            ActionButton("Send offer", () => Send(false), true))));
        savedButtons.Visibility = Visibility.Collapsed;
        savedButtons.Children.Add(ActionButton("Use saved folder & name", async () =>
        {
            if (savedReceiver is not { } saved) return;
            await UseFolder(Label(saved, "folder"));
            name.Text = Label(saved, "name");
        }));
        savedButtons.Children.Add(ActionButton("Forget", () => SaveReceiver(false)));
        receiving.Children.Add(Card(RelayStack(Heading("Where to save files"), destination,
            RelayRow(ActionButton("Choose folder", async () =>
            {
                var path = await OpenFolderAsync();
                if (path != null) await UseFolder(path);
            }), ActionButton("Open resume folder", async () =>
            {
                if (folder == null) throw new InvalidOperationException("Choose a receive folder first.");
                var path = await CallAsync(new { op = "resumeFolder", path = folder });
                await ShowRelayFolder(path.GetString() ?? throw new InvalidOperationException("No resume folder."));
            })), keep, RelayText("Resume keeps unencrypted blocks under .relay-resume-v1 and may need twice the free space."),
            Heading("Remembered receiver"), savedLabel, savedButtons, ActionButton("Remember folder & display name", () => SaveReceiver(true)))));
        receiving.Children.Add(Card(RelayStack(Heading("One connection · five minutes"), adapter,
            ActionButton("List addresses", async () =>
            {
                var result = await CallAsync(new { op = "adapters" });
                adapter.ItemsSource = result.EnumerateArray().Select(x => x.GetString()).ToArray();
                adapter.SelectedIndex = 0;
            }), RelayText("127.0.0.1 is for this PC only. Give the code only to your sender."),
            ActionButton("Create private invitation", () => Receive(false), true))));
        receiving.Children.Add(Card(RelayStack(Heading("Or be visible nearby"), name,
            RelayText("Your chosen name and address are visible on this network until a sender connects or sharing expires."),
            ActionButton("Share nearby", () => Receive(true)))));
        interrupted.Click += async (_, _) => await GuardAsync(ReadReceipts);
        activity.Content = RelayStack(Card(RelayStack(status, compare, countdown, details, incoming.Panel,
            progress, decisions, cancel)), Heading("This session · last 30 transfers"),
            RelayRow(interrupted, ActionButton("Clear history", async () =>
            {
                if (active || starting) throw new InvalidOperationException("Finish the current operation first.");
                if (!await ConfirmAsync("Clear session activity?", "Discard receipts and interrupted attempts. Files and resume data are not affected.", "Clear")) return;
                await CallAsync(new { op = "clearHistory", confirmed = true });
                status.Text = "No transfer in progress";
                details.Text = "Start a transfer from Send or Receive.";
                await ReadReceipts();
            })), receipts);
        AddPage("Send", "\uE724", new ScrollViewer { Content = RelayStack(activeHint, sending) }, ReadQueue);
        AddPage("Receive", "\uE896", new ScrollViewer { Content = RelayStack(receiveHint, receiving) }, LoadReceiver);
        AddPage("Activity", "\uE81C", activity, ReadReceipts);
    }
}
