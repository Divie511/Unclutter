using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.Windows.Storage.Pickers;

namespace Unclutter.Windows;

public sealed partial class MainWindow : Window
{
    private NativeApi? _api;
    private bool _started;
    private bool _busy;
    private KnownFolder[] _known = [];
    private SavedFolder[] _saved = [];

    public MainWindow()
    {
        InitializeComponent();
        AppWindow.Resize(new global::Windows.Graphics.SizeInt32(980, 620));
    }

    private async void OnLoaded(object sender, RoutedEventArgs args)
    {
        if (_started)
            return;
        _started = true;
        await RunAsync(async () =>
        {
            var startup = await Task.Run(() =>
            {
                var api = new NativeApi();
                var known = api.Call<KnownFolder[]>(new { type = "known_folders" });
                return (Api: api, Known: known);
            });
            _api = startup.Api;
            _known = startup.Known;
            await RefreshAsync();
        });
    }

    private async void OnRefresh(object sender, RoutedEventArgs args)
    {
        if (_api is null)
            return;
        await RunAsync(RefreshAsync);
    }

    private async void OnAddFolder(object sender, RoutedEventArgs args)
    {
        var api = _api;
        if (api is null)
            return;
        await RunAsync(async () =>
        {
            var picker = new FolderPicker(AppWindow.Id) { CommitButtonText = "Add folder" };
            var result = await picker.PickSingleFolderAsync();
            if (result is not null)
                await SetFolderAsync(api, ToUnits(result.Path), true);
        });
    }

    private Task SetFolderAsync(NativeApi api, ushort[] path, bool enabled) =>
        PersistFolderAsync(api, new
        {
            type = "set_folder_enabled",
            database_path = api.DatabasePath,
            path_utf16 = path,
            enabled
        });

    private async Task PersistFolderAsync(NativeApi api, object command)
    {
        await Task.Run(() => api.Call<object?>(command));
        await RefreshAsync();
    }

    private async Task RefreshAsync()
    {
        var api = _api!;
        ReviewFiles.ItemsSource = null;
        ScanNotice.IsOpen = false;
        StatusText.Text = "Scanning selected folders…";
        var saved = await Task.Run(() => api.Call<SavedFolder[]>(new
        {
            type = "list_folders",
            database_path = api.DatabasePath
        }));
        _saved = saved;
        RenderFolders();
        var review = await Task.Run(() => api.Call<ReviewResult>(new
        {
            type = "scan_review",
            database_path = api.DatabasePath
        }));

        ReviewFiles.ItemsSource = review.Files;
        StatusText.Text = (review.EnabledFolders, review.Files.Length, review.Issues.Length) switch
        {
            (0, _, _) => "Select folders for review.",
            (_, 0, 0) => "No files currently for review.",
            (_, 0, _) => "No files shown. Some locations couldn’t be checked.",
            _ => $"Files older than {review.ReviewDays} days: {review.Files.Length}"
        };
        if (review.SkippedEntries > 0)
            StatusText.Text += $"  ·  Entries excluded: {review.SkippedEntries}";

        var issues = review.Issues.Select(issue => issue.FailedEntries is int failed
            ? $"{issue.Folder} ({failed} entries couldn’t be checked): {issue.Message}"
            : $"{issue.Folder}: {issue.Message}").ToList();
        if (issues.Count > 0)
        {
            var details = string.Join(Environment.NewLine, issues.Take(3));
            if (issues.Count > 3)
                details += $"{Environment.NewLine}Other location warnings: {issues.Count - 3}";
            ShowNotice("Some locations couldn’t be fully checked", details, InfoBarSeverity.Warning);
        }
    }

    private void RenderFolders()
    {
        FolderChecks.Children.Clear();
        var suggestions = _known.Where(folder => folder.PathUtf16 is not null)
            .DistinctBy(folder => ToPath(folder.PathUtf16!)).ToList();
        foreach (var folder in suggestions)
        {
            var path = folder.PathUtf16!;
            var saved = _saved.FirstOrDefault(item => item.PathUtf16.SequenceEqual(path));
            AddCheck(KnownLabel(folder.Id), path, saved?.Enabled ?? false, false);
        }
        foreach (var folder in _saved.Where(folder =>
            !suggestions.Any(item => item.PathUtf16!.SequenceEqual(folder.PathUtf16))))
        {
            var path = ToPath(folder.PathUtf16);
            var name = Path.GetFileName(Path.TrimEndingDirectorySeparator(path));
            AddCheck(folder.Label ?? (string.IsNullOrEmpty(name) ? path : name),
                folder.PathUtf16, folder.Enabled, true);
        }
    }

    private void AddCheck(string label, ushort[] path, bool enabled, bool removable)
    {
        var check = new CheckBox
        {
            IsChecked = enabled,
            IsEnabled = !_busy,
            Content = new TextBlock { Text = label, TextTrimming = TextTrimming.CharacterEllipsis }
        };
        AutomationProperties.SetName(check, label);
        ToolTipService.SetToolTip(check, ToPath(path));
        check.Click += async (_, _) =>
        {
            if (_api is { } api)
                await RunAsync(() => SetFolderAsync(api, path, check.IsChecked == true));
        };
        var row = new Grid { ColumnSpacing = 4 };
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        row.Children.Add(check);
        if (removable)
        {
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var remove = new Button { Content = "Remove", IsEnabled = !_busy };
            AutomationProperties.SetName(remove, $"Remove {label}");
            remove.Click += async (_, _) =>
            {
                if (_api is { } api)
                    await RunAsync(() => PersistFolderAsync(api, new
                    {
                        type = "remove_folder", database_path = api.DatabasePath, path_utf16 = path
                    }));
            };
            Grid.SetColumn(remove, 1);
            row.Children.Add(remove);
        }
        FolderChecks.Children.Add(row);
    }

    private async Task RunAsync(Func<Task> operation)
    {
        if (_busy)
            return;
        _busy = true;
        SetBusy(true);
        try
        {
            await operation();
        }
        catch (Exception error)
        {
            StatusText.Text = "Review could not be updated.";
            RenderFolders();
            ShowNotice("Unclutter couldn’t complete the operation", error.Message, InfoBarSeverity.Error);
        }
        finally
        {
            _busy = false;
            SetBusy(false);
        }
    }

    private void SetBusy(bool busy)
    {
        AddFolderButton.IsEnabled = !busy && _api is not null;
        RefreshButton.IsEnabled = !busy && _api is not null;
        FolderChecks.IsHitTestVisible = !busy;
        foreach (Grid row in FolderChecks.Children)
        {
            foreach (Control control in row.Children)
                control.IsEnabled = !busy;
        }
        Progress.IsActive = busy;
        Progress.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
    }

    private void ShowNotice(string title, string message, InfoBarSeverity severity)
    {
        ScanNotice.Title = title;
        ScanNotice.Message = message;
        ScanNotice.Severity = severity;
        ScanNotice.IsOpen = true;
    }

    private static string KnownLabel(string id) => id == "downloads" ? "Downloads" : "Screenshots";
    private static ushort[] ToUnits(string path) => path.Select(unit => (ushort)unit).ToArray();
    private static string ToPath(ushort[] units) => new(units.Select(unit => (char)unit).ToArray());

    private sealed record KnownFolder(string Id, ushort[]? PathUtf16);
    private sealed record SavedFolder(ushort[] PathUtf16, string? Label, bool Enabled);
    public sealed record QueueFile(string Filename, string Folder);
    private sealed record ScanIssue(string Folder, string Message, int? FailedEntries);
    private sealed record ReviewResult(QueueFile[] Files, int EnabledFolders, int ReviewDays,
        int SkippedEntries, ScanIssue[] Issues);
}
