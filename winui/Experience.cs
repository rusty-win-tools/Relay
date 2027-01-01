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

    private static TextBlock RelayNote(string text)
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        return note;
    }

    private static CheckBox RelayOption(string text)
    {
        var option = new CheckBox { Content = new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap } };
        AutomationProperties.SetName(option, text);
        return option;
    }

    private static TextBlock RelayText(string text = "") => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true,
    };

    private sealed class ManifestList
    {
        private readonly ListView rows = new()
        {
            MaxHeight = 282, SelectionMode = ListViewSelectionMode.Single, ItemContainerStyle = StyleFor("ResultItem")
        };
        private readonly TextBox filter = new() { PlaceholderText = "Filter by name or size", MaxLength = 255 };
        private readonly TextBlock count = RelayNote("");
        private readonly TextBlock detail = RelayText();
        private readonly Border header = RustyUi.Inset(Line("File", "Size", true));
        private (string Name, string Size, string Description)[] source = [];
        private int[] visible = [];

        internal StackPanel Panel { get; }
        internal int Count => source.Length;
        internal Action<bool>? CanRemove { get; set; }
        internal int Selected => rows.SelectedIndex >= 0 && rows.SelectedIndex < visible.Length
            ? visible[rows.SelectedIndex] : -1;

        private static Grid Line(string name, string size, bool muted = false) => RustyUi.Cells(
            (RustyUi.Cell(name, muted: muted), 3), (RustyUi.Cell(size, numeric: true, muted: muted), 1.1));

        internal ManifestList(string label)
        {
            AutomationProperties.SetName(rows, label);
            AutomationProperties.SetName(filter, $"Filter {label}");
            header.Padding = new Thickness(10, 5, 10, 5);
            // Build cells only for realized files, not the whole 2,048-file offer.
            rows.ContainerContentChanging += (_, args) =>
            {
                if (args.InRecycleQueue || args.ItemIndex < 0 || args.ItemIndex >= visible.Length) return;
                var file = source[visible[args.ItemIndex]];
                var row = args.ItemContainer;
                row.Padding = new Thickness(10, 0, 10, 0);
                row.Margin = new Thickness(0);
                row.Content = Line(file.Name, file.Size);
                AutomationProperties.SetName(row, file.Description);
                ToolTipService.SetToolTip(row, file.Description);
                args.Handled = true;
            };
            rows.SelectionChanged += (_, _) =>
            {
                int index = Selected;
                detail.Text = index < 0 ? "" : source[index].Description;
                detail.Visibility = ShowIf(index >= 0);
                CanRemove?.Invoke(index >= 0);
            };
            filter.TextChanged += (_, _) => Filter();
            Panel = RelayStack(filter, count, header, rows, detail);
            Panel.Spacing = 6;
            Panel.Visibility = Visibility.Collapsed;
        }

        internal void Load(JsonElement files = default)
        {
            rows.ItemsSource = null;
            visible = [];
            source = files.ValueKind == JsonValueKind.Array ? files.EnumerateArray().Select(file =>
            {
                string name = Label(file, "name"), size = Size(Number(file, "bytes"));
                return (name, size, $"{size}   ·   {name}");
            }).ToArray() : [];
            if (filter.Text.Length == 0) Filter();
            else filter.Text = "";
            Panel.Visibility = ShowIf(source.Length > 0);
        }

        private void Filter()
        {
            string query = filter.Text.Trim();
            rows.SelectedIndex = -1;
            visible = Enumerable.Range(0, source.Length)
                .Where(i => source[i].Description.Contains(query, StringComparison.OrdinalIgnoreCase)).ToArray();
            rows.ItemsSource = visible.Select(i => source[i].Description).ToArray();
            header.Visibility = rows.Visibility = ShowIf(visible.Length > 0);
            detail.Visibility = Visibility.Collapsed;
            CanRemove?.Invoke(false);
            count.Text = visible.Length == 0
                ? "No matching files. Clear the filter to see the entire offer."
                : $"{visible.Length:N0} of {source.Length:N0} shown · Filtering does not change the offer.";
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
        AutomationProperties.SetName(busy, "Preparing files");
        var dropHint = RustyUi.Empty("\uE8B7", "Drop files or folders here",
            "Review up to 2,048 files before connecting. Nothing is sent until you confirm.");
        dropHint.Style = StyleFor("Inset");
        dropHint.Visibility = Visibility.Collapsed;
        var address = new TextBox { Header = "Receiver address and port", PlaceholderText = "IPv4:port", MaxLength = 32 };
        var code = new PasswordBox { Header = "One-time invitation code", PlaceholderText = "Four groups of four characters", MaxLength = 32 };
        var allowResume = RelayOption("Allow the receiver to keep interrupted data and resume later");
        var devices = new ComboBox { Header = "Nearby PCs", PlaceholderText = "Select a Relay announcement", HorizontalAlignment = HorizontalAlignment.Stretch };
        var radarStatus = RelayNote("Hidden. Listen only when you want to connect.");
        var adapter = new ComboBox { Header = "Local IPv4 interface", PlaceholderText = "List addresses, then select one", HorizontalAlignment = HorizontalAlignment.Stretch };
        var destination = RelayText("Choose a private folder. Received files go into a new Relay folder.");
        var savedLabel = RelayText("No destination saved.");
        var savedButtons = RustyUi.Toolbar();
        var name = new TextBox { Header = "Name for nearby sharing only", Text = "Windows PC", MaxLength = 32 };
        var keep = RelayOption("Keep and resume interrupted transfers in this folder");
        var status = Heading("No transfer in progress");
        status.TextWrapping = TextWrapping.Wrap;
        var details = RelayText("Start a transfer from Send or Receive.");
        var compare = RelayText();
        compare.FontSize = 22;
        compare.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        var countdown = Caption("");
        var codePanel = RustyUi.Inset(RelayStack(compare, countdown));
        codePanel.Visibility = Visibility.Collapsed;
        var progress = new ProgressBar { Maximum = 100 };
        AutomationProperties.SetName(progress, "Transfer progress");
        var completed = RustyUi.Cell("", true);
        var totalSize = RustyUi.Cell("", true);
        var rate = RustyUi.Cell("", true);
        var progressPanel = RelayStack(progress, TransferLine("Complete", "Total", "Rate", true),
            RustyUi.Cells((completed, 1.2), (totalSize, 1.2), (rate, 1.4)));
        progressPanel.Spacing = 5;
        progressPanel.Visibility = Visibility.Collapsed;
        var incoming = new ManifestList("Incoming files for review");
        var receipts = RelayStack();
        var interrupted = new CheckBox { Content = "Interrupted only" };
        var activity = new ScrollViewer();
        var sending = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var receiving = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var browser = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch };
        var invitation = new ContentControl { HorizontalContentAlignment = HorizontalAlignment.Stretch, Visibility = Visibility.Collapsed };
        var browserQueue = RelayText("Add files or drop a folder here.");
        var browserAdd = RustyUi.Toolbar();
        var browserSend = RustyUi.Toolbar();
        browserSend.Visibility = Visibility.Collapsed;
        var browserFolder = RelayText("Choose a private folder on this PC.");
        var browserHint = RelayNote("");
        var browserBanner = Banner(browserHint);
        var browserText = new TextBox
        {
            Header = "Text to send", PlaceholderText = "Type or paste here", TextWrapping = TextWrapping.Wrap,
            AcceptsReturn = true, MinHeight = 96, MaxHeight = 180, MaxLength = 262144
        };
        bool sharingText = false;
        var activeHint = RelayNote("");
        var receiveHint = RelayNote("");
        var idleActions = RustyUi.Toolbar(PageButton("Send files", 0), PageButton("Receive files", 1));
        var activeBanner = Banner(activeHint);
        var receiveBanner = Banner(receiveHint);
        string? folder = null;
        int count = 0;
        long version = -1, current = 0, seen = 0;
        bool active = false, listening = false, polling = false, preparing = false, starting = false, saving = false;
        JsonElement? savedReceiver = null;
        string kind = "", deviceSignature = "";
        JsonElement[] peers = [];
        Button PageButton(string text, int index) => ActionButton(text, () =>
        {
            GoTo(index);
            return Task.CompletedTask;
        });

        Border Banner(TextBlock hint)
        {
            var banner = RustyUi.Inset(Row(new FontIcon { Glyph = "\uE81C", FontSize = 16 }, hint,
                PageButton("View activity", 2)));
            banner.Visibility = Visibility.Collapsed;
            return banner;
        }

        void SetActive(bool running)
        {
            active = running;
            sending.IsEnabled = receiving.IsEnabled = browser.IsEnabled = !running;
            sending.Opacity = receiving.Opacity = browser.Opacity = running ? 0.65 : 1;
            activeBanner.Visibility = receiveBanner.Visibility = browserBanner.Visibility = ShowIf(running);
            idleActions.Visibility = ShowIf(!running);
        }

        var queueActions = RustyUi.Toolbar();
        queueActions.Visibility = Visibility.Collapsed;
        var remove = new ContentControl { Content = ActionButton("Remove selected", async () =>
        {
            if (queue.Selected < 0) throw new InvalidOperationException("Select a file to remove.");
            await CallAsync(new { op = "remove", version, index = queue.Selected });
            await ReadQueue();
        }) };
        queue.CanRemove = enabled => remove.IsEnabled = enabled;
        queueActions.Children.Add(remove);
        queueActions.Children.Add(ActionButton("Clear queue", async () =>
        {
            if (count == 0 || !await ConfirmAsync("Clear the queue?", "This removes the selected inputs from Relay, not your files.", "Clear")) return;
            await CallAsync(new { op = "clear", version });
            await ReadQueue();
        }));

        CanClosePreviewAsync = async () =>
        {
            if (starting || saving) return false;
            if (!active && count == 0 && string.IsNullOrWhiteSpace(browserText.Text)) return true;
            return await ConfirmAsync(active ? "Stop this transfer?" : "Discard unsent items?",
                "Closing Relay cancels active requests and clears queued file names, unsent text and receipts. Files and any retained resume data stay on disk.", "Close Relay");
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
                save ? $"Save {receiver.name} and {folder} in this PC’s Relay profile as plain text. Sharing, invitations, adapters and resume choices are not saved."
                    : "Only the saved location and name will be removed. Received files and resume data stay on disk.",
                save ? "Remember" : "Forget")) return;
            saving = true;
            try { DisplayReceiver(await CallAsync(new { op = "receiver", save, receiver, previous, confirmed = true })); }
            finally { saving = false; }
        }

        Task UseFolder(string location)
        {
            if (active || starting) throw new InvalidOperationException("Finish the current operation first.");
            browserFolder.Text = destination.Text = folder = location;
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
            dropHint.Visibility = ShowIf(count == 0);
            queueActions.Visibility = ShowIf(count > 0);
            summary.Text = count == 0 ? "Files to offer" : $"{count:N0} {(count == 1 ? "file" : "files")}   ·   {Size(Number(saved, "total"))}";
            browserAdd.Visibility = ShowIf(count == 0);
            browserSend.Visibility = ShowIf(count > 0);
            browserQueue.Text = count == 0 ? "Add files or drop a folder here."
                : summary.Text + "\n" + string.Join("\n", saved.GetProperty("items").EnumerateArray()
                    .Take(3).Select(item => Label(item, "name"))) + (count > 3 ? $"\n+ {count - 3:N0} more" : "");
        }

        static Grid TransferLine(string first, string second, string third, bool muted = false) => RustyUi.Cells(
            (RustyUi.Cell(first, true, muted), 1.2), (RustyUi.Cell(second, true, muted), 1.2),
            (RustyUi.Cell(third, true, muted), 1.4));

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
                    var note = RelayStack(RustyUi.Toolbar(RustyUi.Badge(state), Caption(time)),
                        Label(target.Length == 0 ? "Sending interrupted" : "Receiving interrupted"));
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
                var peer = RelayText($"{direction} {Label(entry, "peer")}");
                peer.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
                var figures = RelayStack(TransferLine("Files", "Total", "Duration", true),
                    TransferLine($"{Number(entry, "count"):N0}", Size(Number(entry, "total")),
                        $"{entry.GetProperty("seconds").GetDouble():N1} s"));
                figures.Spacing = 3;
                var pane = RelayStack(RustyUi.Toolbar(RustyUi.Badge("Verified"), Caption(time)), peer,
                    RustyUi.Inset(figures));
                if (entry.GetProperty("reused").ValueKind == JsonValueKind.Number)
                    pane.Children.Add(RelayNote($"Reused {Size(Number(entry, "reused"))} · skipped {Number(entry, "skipped")} whole files · {Size(Number(entry, "total") - Number(entry, "reused"))} transferred"));
                if (entry.GetProperty("cleanup").GetBoolean())
                    pane.Children.Add(RelayText("Some resume data may remain in .relay-resume-v1. Check before retrying."));
                if (location.Length > 0)
                {
                    pane.Children.Add(RelayText(location));
                    pane.Children.Add(ActionButton("Open received folder", () => ShowRelayFolder(location)));
                }
                receipts.Children.Add(Card(pane));
            }
            if (receipts.Children.Count == 0) receipts.Children.Add(interrupted.IsChecked == true
                ? RustyUi.Empty("\uE73E", "No interrupted transfers", "Clear the filter to see verified receipts.")
                : RustyUi.Empty("\uE81C", "No transfers yet", "Verified receipts and interrupted attempts appear here until you close Relay."));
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
                (offer ? $"{(sharingText ? "Your text as Shared text.txt" : summary.Text)}\nOnly names and sizes are sent until they accept." : $"{details.Text}\nOnly accept files you expected from this sender.") +
                (sharingText ? "" : "\nThis includes every file, even those hidden by a filter."),
                offer ? "Codes match — send offer" : "Codes match — receive files")) return;
            await CallAsync(new { op = "decide", id, compare = comparison, accept });
        }

        var approve = ActionButton("Accept files", () => Decide(true), true);
        var decline = ActionButton("Decline", () => Decide(false));
        var decisions = RustyUi.Toolbar(approve, decline);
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
                invitation.Visibility = Visibility.Collapsed;
                invitation.Content = null;
                sharingText = task.TryGetProperty("fromQueue", out var queued) && !queued.GetBoolean()
                    && task.GetProperty("destination").ValueKind == JsonValueKind.Null;
                incoming.Load();
                decisions.Visibility = progressPanel.Visibility = Visibility.Collapsed;
                if (phase is "review" or "compare" or "browser") activity.ChangeView(null, 0, null);
            }
            cancel.Visibility = Visibility.Visible;
            if (task.TryGetProperty("code", out var value)) compare.Text = value.GetString() ?? "";
            if (task.TryGetProperty("seconds", out var time)) countdown.Text = $"Expires in {time.GetInt64()} seconds";
            countdown.Visibility = ShowIf(countdown.Text.Length > 0);
            codePanel.Visibility = ShowIf(compare.Text.Length > 0 || countdown.Text.Length > 0);
            var target = Label(task, "destination");
            bool web = task.TryGetProperty("browser", out _);
            var resume = task.TryGetProperty("resume", out var allowed) && allowed.GetBoolean() ? "Resume enabled." : "Resume off.";
            switch (phase)
            {
                case "browser":
                    status.Text = "Scan to connect";
                    details.Text = $"Open this one-use link on the same Wi-Fi ({Label(task, "endpoint")}). " +
                        "Check the certificate if prompted, then compare the code on both screens.";
                    invitation.Content ??= BrowserInvitation(task.GetProperty("card"));
                    invitation.Visibility = Visibility.Visible;
                    break;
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
                    details.Text = web ? "Review the file list in the browser and choose Receive files."
                        : "Compare this new code before they accept. Stop if it differs. " + resume;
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
                    progressPanel.Visibility = Visibility.Visible;
                    completed.Text = Size(done);
                    totalSize.Text = Size(total);
                    rate.Text = $"{Size(task.GetProperty("rate").GetDouble())}/s";
                    details.Text = Label(task, "file");
                    if (task.GetProperty("reused").ValueKind == JsonValueKind.Number)
                        details.Text += $"\n{Size(Number(task, "reused"))} reused  ·  {Number(task, "skipped"):N0} whole files skipped";
                    break;
                default:
                    status.Text = Label(task, "label");
                    details.Text = target;
                    break;
            }
            approve.Content = phase == "compare" ? "Codes match — send offer" : "Accept files";
            decisions.Visibility = phase is "review" or "compare" && !task.GetProperty("decided").GetBoolean()
                ? Visibility.Visible : Visibility.Collapsed;
            activeHint.Text = receiveHint.Text = browserHint.Text = status.Text;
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
                SetActive(false);
                activeHint.Text = receiveHint.Text = browserHint.Text = compare.Text = countdown.Text = "";
                invitation.Content = null;
                invitation.Visibility = Visibility.Collapsed;
                codePanel.Visibility = Visibility.Collapsed;
                decisions.Visibility = cancel.Visibility = progressPanel.Visibility = busy.Visibility = Visibility.Collapsed;
                incoming.Load();
                var result = snapshot.GetProperty("result");
                bool success = result.ValueKind == JsonValueKind.Object && result.GetProperty("ok").GetBoolean();
                if (sharingText && success) browserText.Text = "";
                sharingText = false;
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
            SetActive(true);
            preparing = adding;
            activeHint.Text = receiveHint.Text = browserHint.Text = "Preparing…";
            if (adding) busy.Visibility = Visibility.Visible;
            else { code.Password = ""; GoTo(2); }
            relayTimer.Start();
            await Tick();
        }

        async Task QueueInputs(string[] paths, bool handoff = false)
        {
            if (active || starting) throw new InvalidOperationException("Finish the current operation before adding inputs.");
            if (paths.Length == 0) return;
            if (handoff || hostIndex != 3) GoTo(0);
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

        async Task AddFolder()
        {
            if (await OpenFolderAsync() is { } path) await QueueInputs([path]);
        }

        foreach (var surface in new[] { sending, browser })
        {
            surface.AllowDrop = true;
            surface.DragOver += (_, args) =>
            {
                if (!active && !starting && args.DataView.Contains(StandardDataFormats.StorageItems))
                    args.AcceptedOperation = DataPackageOperation.Copy;
            };
            surface.Drop += async (_, args) =>
            {
                args.Handled = true;
                if (!args.DataView.Contains(StandardDataFormats.StorageItems)) return;
                await GuardAsync(async () => await QueueInputs((await args.DataView.GetStorageItemsAsync()).Select(i => i.Path).ToArray()));
            };
        }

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

        var queueCard = Card(RelayStack(summary, busy,
            RustyUi.Toolbar(ActionButton("Add files", AddFiles, true), ActionButton("Add folder", AddFolder)),
            dropHint, queue.Panel, queueActions, allowResume));
        queueCard.VerticalAlignment = VerticalAlignment.Top;
        var nearbyCard = Card(RelayStack(Heading("Connect nearby"), radarStatus, devices,
            RustyUi.Toolbar(listen, ActionButton("Connect to selected", () => Send(true)))));
        var invitationCard = Card(RelayStack(Heading("Use an invitation"), address, code,
            ActionButton("Send offer", () => Send(false), true)));
        sending.Content = RustyUi.Pair(queueCard, RelayStack(nearbyCard, invitationCard), 750, 1.2);

        savedButtons.Visibility = Visibility.Collapsed;
        savedButtons.Children.Add(ActionButton("Use saved folder & name", async () =>
        {
            if (savedReceiver is not { } saved) return;
            await UseFolder(Label(saved, "folder"));
            name.Text = Label(saved, "name");
        }));
        savedButtons.Children.Add(ActionButton("Forget", () => SaveReceiver(false)));
        var folderCard = Card(RelayStack(Heading("Where to save files"), RustyUi.Inset(destination),
            RustyUi.Toolbar(ActionButton("Choose folder", async () =>
            {
                var path = await OpenFolderAsync();
                if (path != null) await UseFolder(path);
            }, true), ActionButton("Open resume folder", async () =>
            {
                if (folder == null) throw new InvalidOperationException("Choose a receive folder first.");
                var path = await CallAsync(new { op = "resumeFolder", path = folder });
                await ShowRelayFolder(path.GetString() ?? throw new InvalidOperationException("No resume folder."));
            })), keep, RelayNote("Resume keeps unencrypted blocks under .relay-resume-v1 and may need twice the free space.")));
        var savedCard = Card(RelayStack(Heading("Remembered receiver"), savedLabel, savedButtons,
            ActionButton("Remember folder & display name", () => SaveReceiver(true))));
        var interfaceCard = Card(RelayStack(Heading("One connection · five minutes"), adapter,
            ActionButton("List addresses", async () =>
            {
                var result = await CallAsync(new { op = "adapters" });
                adapter.ItemsSource = result.EnumerateArray().Select(x => x.GetString()).ToArray();
                adapter.SelectedIndex = 0;
            }), RelayNote("Both modes use this interface. 127.0.0.1 is for this PC only. Give the code only to your sender."),
            ActionButton("Create private invitation", () => Receive(false), true)));
        var sharingCard = Card(RelayStack(Heading("Or be visible nearby"), name,
            RelayNote("Your chosen name and address are visible on this network until a sender connects or sharing expires."),
            ActionButton("Share nearby", () => Receive(true))));
        receiving.Content = RustyUi.Pair(RelayStack(folderCard, savedCard), RelayStack(interfaceCard, sharingCard), 730);

        var browserAdapter = new ComboBox
        {
            Header = "This PC's Wi-Fi or LAN address", PlaceholderText = "Choose a private adapter",
            HorizontalAlignment = HorizontalAlignment.Stretch
        };
        async Task BrowserAddresses()
        {
            string? previous = browserAdapter.SelectedItem as string;
            var addresses = (await CallAsync(new { op = "browserAdapters" })).EnumerateArray()
                .Select(x => x.GetString()).ToArray();
            browserAdapter.ItemsSource = addresses;
            if (previous != null && addresses.Contains(previous)) browserAdapter.SelectedItem = previous;
            else if (addresses.Length == 2) browserAdapter.SelectedIndex = 0;
        }

        async Task StartBrowser(string mode)
        {
            if (active || starting) { GoTo(2); return; }
            if (browserAdapter.SelectedItem is not string ip)
                throw new InvalidOperationException("Select the address on the same Wi-Fi as the other device.");
            string selection = mode switch
            {
                "send" when count == 0 => throw new InvalidOperationException("Add files or a folder first."),
                "send" => $"Offer the whole queue: {summary.Text}, including any hidden by a filter.",
                "receive" when folder == null => throw new InvalidOperationException("Choose a local folder first."),
                "receive" => $"Review one incoming offer before saving to {folder}.",
                _ when string.IsNullOrWhiteSpace(browserText.Text) => throw new InvalidOperationException("Enter some text first."),
                _ => "Offer the text shown here as Shared text.txt. Your file queue will not be sent."
            };
            var request = new
            {
                op = "browser", ip, mode, version, confirmed = true,
                path = mode == "receive" ? folder : null,
                text = mode == "text" ? browserText.Text : null
            };
            if (await ConfirmAsync("Create a private invitation?", selection +
                $"\nListen on {ip} for one browser for five minutes. Compare the codes before you approve." +
                (ip == "127.0.0.1" ? "\nThis link works on this PC only." : ""), "Show QR code"))
                await Begin(request);
        }

        var connectCard = Card(RelayStack(Heading("Pair over Wi-Fi"),
            RelayNote("Use a browser on an iPhone, iPad, Android device, Mac or PC. No extra app or account."),
            browserAdapter, ActionButton("Refresh addresses", BrowserAddresses),
            RelayNote("Choose the adapter on the same private network. 127.0.0.1 is only for this PC."),
            RelayNote("Each link uses a temporary HTTPS certificate. If prompted, verify its fingerprint in Activity. Never install a certificate.")));
        browserAdd.Children.Add(ActionButton("Add files", AddFiles, true));
        browserAdd.Children.Add(ActionButton("Add folder", AddFolder));
        browserSend.Children.Add(PageButton("Review queue", 0));
        browserSend.Children.Add(ActionButton("Send queue", () => StartBrowser("send"), true));
        var sendCard = Card(RelayStack(Heading("Send to a browser"), browserQueue, browserAdd, browserSend,
            RelayNote("Up to 512 MiB. Save files individually or as a ZIP. On Apple devices, Share can hand files to AirDrop when supported.")));
        var getCard = Card(RelayStack(Heading("Receive from a browser"), browserFolder,
            RustyUi.Toolbar(ActionButton("Choose folder", async () =>
            {
                if (await OpenFolderAsync() is { } path) await UseFolder(path);
            }), ActionButton("Receive files", () => StartBrowser("receive"), true)),
            RelayNote("Review names and sizes on this PC before accepting. No automatic saving or resume.")));
        var noteCard = Card(RelayStack(Heading("Share a note"), browserText,
            RustyUi.Toolbar(ActionButton("Send text", () => StartBrowser("text")), ActionButton("Clear", () =>
            {
                browserText.Text = "";
                return Task.CompletedTask;
            }))));
        browser.Content = RustyUi.Pair(RelayStack(connectCard, noteCard), RelayStack(sendCard, getCard), 710);

        interrupted.Click += async (_, _) => await GuardAsync(ReadReceipts);
        var currentCard = Card(RelayStack(status, codePanel, details, progressPanel, incoming.Panel, decisions, cancel, invitation, idleActions));
        currentCard.VerticalAlignment = VerticalAlignment.Top;
        var history = RelayStack(Heading("This session · last 30 transfers"),
            RustyUi.Toolbar(interrupted, ActionButton("Clear history", async () =>
            {
                if (active || starting) throw new InvalidOperationException("Finish the current operation first.");
                if (!await ConfirmAsync("Clear session activity?", "Discard receipts and interrupted attempts. Files and resume data are not affected.", "Clear")) return;
                await CallAsync(new { op = "clearHistory", confirmed = true });
                status.Text = "No transfer in progress";
                details.Text = "Start a transfer from Send or Receive.";
                await ReadReceipts();
            })), receipts);
        activity.Content = RustyUi.Pair(currentCard, history, 760, 1.18);
        AddPage("Send", "\uE724", new ScrollViewer { Content = RelayStack(activeBanner, sending) }, ReadQueue,
            PageButton("Phone or browser", 3));
        AddPage("Receive", "\uE896", new ScrollViewer { Content = RelayStack(receiveBanner, receiving) }, LoadReceiver,
            PageButton("Phone or browser", 3));
        AddPage("Activity", "\uE81C", activity, ReadReceipts);
        AddPage("Phone or browser", "\uE8EA", new ScrollViewer { Content = RelayStack(browserBanner, browser) }, async () =>
        {
            await ReadQueue();
            if (!active && !starting) await BrowserAddresses();
        });
    }
}
