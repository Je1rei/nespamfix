using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace NetFix.Services.Vpn;

internal sealed class VpnProcessTree(IEnumerable<string> rootNames)
{
    private const uint SnapshotProcesses = 0x00000002;
    private const uint QueryLimitedInformation = 0x00001000;
    private const int NoMoreFiles = 18;
    private const int InsufficientBuffer = 122;
    private const int MaxAncestryDepth = 64;

    private static readonly StringComparer IgnoreCase = StringComparer.OrdinalIgnoreCase;
    private static readonly string WindowsDirectory = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
    private static readonly string PackagedAppsDirectory = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "WindowsApps") + Path.DirectorySeparatorChar;
    private static readonly string[] SharedDirectories =
    [
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86),
        Environment.GetFolderPath(Environment.SpecialFolder.CommonProgramFiles),
        Environment.GetFolderPath(Environment.SpecialFolder.CommonProgramFilesX86),
        Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
    ];
    private readonly HashSet<string> _rootNames = new(rootNames, IgnoreCase);
    private readonly CodexFamily? _codex = rootNames.Contains("codex.exe", IgnoreCase) ? new() : null;
    private bool _initialized;
    // Keep roots separate. WFP and Xray already match these by name, but the
    // split driver needs every concrete image, including a second copy of an EXE.
    internal string[] LiveRootPaths { get; private set; } = [];

    internal VpnProcessTree(string[] names, IEnumerable<string> configuredFiles) : this(names)
    {
        if (_codex is not null)
            foreach (string file in configuredFiles) _codex.IncludeRoot(file);
    }
    private Dictionary<uint, Member> _previous = [];

    private sealed record Entry(uint Pid, uint ParentPid, string Name);
    private sealed record Image(long CreationTime, string Path);
    private sealed record Member(Image Image, string? RootDirectory);

    internal sealed record ChildProcess(int Pid, int ParentPid, string Name, string ImagePath)
    {
        internal long Created { get; init; }
    }

    internal static ILookup<int, ChildProcess> ReadLiveChildren() =>
        ReadLiveProcessTree().ToLookup(process => process.ParentPid);

    internal static HashSet<int> FindLiveApplicationTree(IEnumerable<string> executablePaths)
    {
        var exactPaths = executablePaths.ToHashSet(IgnoreCase);
        var processes = ReadLiveProcessTree();
        var roots = processes.Where(process => exactPaths.Contains(process.ImagePath))
            .Select(process => process.Pid).ToHashSet();
        var children = processes.Where(process => process.ParentPid != 0).ToLookup(process => process.ParentPid);
        roots.UnionWith(ListChildren(roots, children).Select(child => child.Pid));
        return roots;
    }

    internal static List<ChildProcess> ReadLiveProcessTree()
    {
        GetSystemTimePreciseAsFileTime(out long snapshotTime);
        var entries = Snapshot();
        var images = entries.Values.ToDictionary(entry => entry.Pid, entry => ReadImage(entry, snapshotTime));
        var processes = new List<ChildProcess>();
        foreach (var entry in entries.Values)
        {
            if (images[entry.Pid] is not { } child) continue;
            int parentPid = images.GetValueOrDefault(entry.ParentPid) is { } parent &&
                parent.CreationTime < child.CreationTime ? (int)entry.ParentPid : 0;
            processes.Add(new ChildProcess((int)entry.Pid, parentPid, entry.Name, child.Path) { Created = child.CreationTime });
        }
        return processes;
    }

    internal static ChildProcess[] ListChildren(IEnumerable<int> group, ILookup<int, ChildProcess> children)
    {
        var pending = new Queue<int>(group);
        var visited = new HashSet<int>(pending);
        var result = new Dictionary<int, ChildProcess>();
        while (pending.TryDequeue(out int pid))
        {
            foreach (var child in children[pid])
            {
                result.TryAdd(child.Pid, child);
                if (visited.Add(child.Pid)) pending.Enqueue(child.Pid);
            }
        }
        return result.Values.OrderBy(child => child.Name, IgnoreCase).ThenBy(child => child.Pid).ToArray();
    }

    internal static ChildProcess[] ListFamily(IEnumerable<int> pids, ILookup<int, ChildProcess> children,
        Dictionary<int, ChildProcess> live, bool codex)
    {
        var roots = pids.Where(live.ContainsKey).Select(id => live[id]).ToArray();
        var folders = roots.Select(item => GetInstallationFolder(item.ImagePath)).OfType<string>().Distinct(IgnoreCase).ToArray();
        var members = ListChildren(roots.Select(item => item.Pid), children)
            .Where(item => folders.Any(folder => item.ImagePath.StartsWith(folder, StringComparison.OrdinalIgnoreCase)))
            .ToDictionary(item => item.Pid);
        if (codex)
            foreach (var item in roots.Where(item => CodexFamily.IsHelper(item.Name))) members[item.Pid] = item;
        return members.Values.OrderBy(item => item.Name, IgnoreCase).ThenBy(item => item.Pid).ToArray();
    }

    // Called sequentially by the connection tracker. A failed snapshot is reported to the caller.
    public string[] ReadDescendantPaths()
    {
        if (_rootNames.Count == 0) return [];
        GetSystemTimePreciseAsFileTime(out long snapshotTime);
        var entries = Snapshot();
        _latestStatus = new(Environment.TickCount64, entries.Values.Select(p => p.Name).ToArray());
        var resolved = new Dictionary<uint, Member?>();
        var images = new Dictionary<uint, Image?>();

        Image? ImageFor(Entry entry)
        {
            if (!images.TryGetValue(entry.Pid, out var image))
            {
                image = ReadImage(entry, snapshotTime);
                images.Add(entry.Pid, image);
            }
            return image;
        }

        Member? Resolve(Entry entry, int depth)
        {
            if (resolved.TryGetValue(entry.Pid, out var cached)) return cached;
            if (depth == MaxAncestryDepth) return null;
            resolved.Add(entry.Pid, null); // An invalid parent cycle cannot provide a lineage.
            if (_rootNames.Contains(entry.Name))
            {
                if (ImageFor(entry) is { } image)
                    resolved[entry.Pid] = new Member(image, GetInstallationFolder(image.Path));
            }
            else if (_previous.TryGetValue(entry.Pid, out var known) &&
                     ImageFor(entry)?.CreationTime == known.Image.CreationTime)
            {
                // Retain a confirmed child after its parent exits, until the child's own identity changes.
                resolved[entry.Pid] = known;
            }
            else if (entries.TryGetValue(entry.ParentPid, out var parent) &&
                     Resolve(parent, depth + 1) is { RootDirectory: { } root, Image: var parentImage } &&
                     ImageFor(entry) is { } childImage && parentImage.CreationTime < childImage.CreationTime)
            {
                resolved[entry.Pid] = new Member(childImage, root);
            }
            return resolved[entry.Pid];
        }

        if (_codex is not null)
        {
            if (!_initialized) _codex.IncludeRoot(CodexFamily.InstalledRoot());
            _initialized = true;
            foreach (var entry in entries.Values)
                if (IgnoreCase.Equals(entry.Name, "codex.exe")) _codex.IncludeRoot(ImageFor(entry)?.Path);
        }
        var candidates = new HashSet<string>(IgnoreCase);
        var roots = new HashSet<string>(IgnoreCase);
        foreach (var entry in entries.Values)
        {
            var member = Resolve(entry, 0);
            if (member is null) continue;
            if (_rootNames.Contains(entry.Name))
                roots.Add(member.Image.Path);
            else if (member.RootDirectory is { } root &&
                member.Image.Path.StartsWith(root, StringComparison.OrdinalIgnoreCase))
                candidates.Add(member.Image.Path);
        }
        LiveRootPaths = roots.Order(IgnoreCase).ToArray();

        // The firewall and Xray ultimately match image paths. A shared path cannot be classified
        // separately by parent, and an unreadable process of the same name is ambiguous.
        var byName = candidates.ToLookup(path => Path.GetFileName(path), IgnoreCase);
        foreach (var entry in entries.Values)
        {
            if (!byName.Contains(entry.Name)) continue;
            var image = ImageFor(entry);
            if (image is null)
            {
                candidates.ExceptWith(byName[entry.Name]);
                continue;
            }
            if (resolved[entry.Pid]?.RootDirectory is not { } root ||
                !image.Path.StartsWith(root, StringComparison.OrdinalIgnoreCase))
                candidates.Remove(image.Path);
        }

        // Dedicated package paths remain valid when the helper is idle or its launcher has exited.
        if (_codex is not null) candidates.UnionWith(_codex.Paths);
        _previous = resolved.Where(item => item.Value is not null)
            .ToDictionary(item => item.Key, item => item.Value!);
        return candidates.Order(IgnoreCase).ToArray();
    }

    internal static string? GetInstallationFolder(string image)
    {
        var directory = Path.GetDirectoryName(image);
        if (directory is null || IgnoreCase.Equals(directory, Path.GetPathRoot(image)) ||
            SharedDirectories.Contains(directory, IgnoreCase))
            return null;
        // Packaged applications may launch helpers from another folder in their own package.
        if (image.StartsWith(PackagedAppsDirectory, StringComparison.OrdinalIgnoreCase))
        {
            int boundary = image.IndexOf(Path.DirectorySeparatorChar, PackagedAppsDirectory.Length);
            if (boundary > PackagedAppsDirectory.Length) return image[..(boundary + 1)];
        }

        var folder = Path.TrimEndingDirectorySeparator(directory) + Path.DirectorySeparatorChar;
        return folder.StartsWith(WindowsDirectory + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase) ||
               IgnoreCase.Equals(directory, WindowsDirectory) ? null : folder;
    }

    private static Image? ReadImage(Entry entry, long snapshotTime)
    {
        using var handle = OpenProcess(QueryLimitedInformation, false, entry.Pid);
        if (handle.IsInvalid || !GetProcessTimes(handle, out long creation, out long exit, out _, out _) ||
            creation <= 0 || creation > snapshotTime || exit != 0)
            return null;

        var path = new StringBuilder(512);
        uint length = (uint)path.Capacity;
        if (!QueryFullProcessImageName(handle, 0, path, ref length))
        {
            if (Marshal.GetLastPInvokeError() != InsufficientBuffer) return null;
            path.EnsureCapacity(32768);
            length = (uint)path.Capacity;
            if (!QueryFullProcessImageName(handle, 0, path, ref length)) return null;
        }

        var executable = path.ToString();
        if (!VpnApplications.IsLocalExecutable(executable) || !IgnoreCase.Equals(Path.GetFileName(executable), entry.Name))
            return null;
        return new Image(creation, Path.GetFullPath(executable));
    }

    private static Dictionary<uint, Entry> Snapshot()
    {
        var result = new Dictionary<uint, Entry>();
        foreach (var entry in EnumerateProcesses())
            result[entry.Pid] = new Entry(entry.Pid, entry.ParentPid, entry.Executable);
        return result;
    }

    // Only the periodic status display may reuse a snapshot. Routing and explicit
    // service checks always enumerate current processes.
    private sealed record StatusSnapshot(long Created, string[] Names);
    private static volatile StatusSnapshot? _latestStatus;

    internal static string[] StatusNames(bool allowRecent)
    {
        var recent = _latestStatus;
        if (allowRecent && recent != null && Environment.TickCount64 - recent.Created < 800)
            return recent.Names;
        return EnumerateProcesses().Select(p => p.Executable).ToArray();
    }

    internal static IEnumerable<(int Id, string Executable)> ProcessNames()
    {
        var names = new List<string>();
        long started = Environment.TickCount64;
        foreach (var entry in EnumerateProcesses())
        {
            names.Add(entry.Executable);
            yield return ((int)entry.Pid, entry.Executable);
        }
        _latestStatus = new(started, names.ToArray());
    }

    private static IEnumerable<ProcessEntry> EnumerateProcesses()
    {
        using var snapshot = CreateToolhelp32Snapshot(SnapshotProcesses, 0);
        if (snapshot.IsInvalid) throw new Win32Exception();
        var entry = new ProcessEntry { Size = (uint)Marshal.SizeOf<ProcessEntry>() };
        if (!Process32First(snapshot, ref entry)) throw new Win32Exception();
        do
        {
            if (entry.Pid != 0) yield return entry;
        } while (Process32Next(snapshot, ref entry));
        if (Marshal.GetLastPInvokeError() != NoMoreFiles) throw new Win32Exception();
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ProcessEntry
    {
        public uint Size;
        public uint Usage;
        public uint Pid;
        public UIntPtr DefaultHeap;
        public uint Module;
        public uint Threads;
        public uint ParentPid;
        public int Priority;
        public uint Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string Executable;
    }

    [DllImport("kernel32.dll")]
    private static extern void GetSystemTimePreciseAsFileTime(out long time);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern SafeFileHandle CreateToolhelp32Snapshot(uint flags, uint process);

    [DllImport("kernel32.dll", EntryPoint = "Process32FirstW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool Process32First(SafeFileHandle snapshot, ref ProcessEntry entry);

    [DllImport("kernel32.dll", EntryPoint = "Process32NextW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool Process32Next(SafeFileHandle snapshot, ref ProcessEntry entry);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern SafeProcessHandle OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint process);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessTimes(SafeProcessHandle process, out long creation, out long exit,
        out long kernel, out long user);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageName(SafeProcessHandle process, uint flags, StringBuilder image, ref uint length);
}
