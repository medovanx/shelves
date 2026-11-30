using Shelves.UI.Desk;

namespace Shelves;

/// <summary>
/// Shelves drawing the desktop itself (Settings.DrawDesktop): one <see cref="DesktopLayer"/> per monitor shows the
/// icons, and Explorer's desktop list is hidden but kept as the store of items and positions. Moves go straight
/// into that list, so they stick when Shelves exits, and Explorer never handles a drop on the desktop, which is
/// what used to shuffle icons.
/// </summary>
sealed partial class ShelvesApp
{
    public List<DesktopLayer> Layers { get; } = [];
    Pt[] layerPositions = [];
    readonly Dictionary<string, bool> dropTargets = new(StringComparer.OrdinalIgnoreCase);
    readonly Dictionary<int, Bitmap?> linkOverlays = [];
    /// <summary>Icons cut to the clipboard, drawn faded until they are pasted.</summary>
    public HashSet<string> CutNames { get; } = new(StringComparer.OrdinalIgnoreCase);
    public Point? LastDesktopPoint { get; private set; }

    // Explorer's icon box, measured from its own list: where the box starts from an item's position, its size,
    // and the height of the part that holds the icon (the label goes below it).
    Point boxOffset = new(-11, 3);
    Size boxSize = new(75, 90);
    public int IconAreaHeight { get; private set; } = 57;
    public int DesktopIconPx { get; private set; } = 48;

    bool LayerMode => Settings.DrawDesktop && !ShotMode && View.Attached;

    /// <summary>Creates, keeps or removes the layers to match the setting and the monitors, and hides Explorer's list under them.</summary>
    void EnsureLayers()
    {
        if (!LayerMode)
        {
            if (Layers.Count == 0) return;
            foreach (var l in Layers) { l.Close(); l.Dispose(); }
            Layers.Clear();
            if (View.Attached && !hiddenAll) ShowExplorerList(true);
            return;
        }
        var screens = Screen.AllScreens;
        foreach (var l in Layers.Where(l => !screens.Any(s => s.DeviceName == l.Screen.DeviceName)).ToList())
        {
            l.Close(); l.Dispose(); Layers.Remove(l);
        }
        foreach (var s in screens)
        {
            var l = Layers.FirstOrDefault(x => x.Screen.DeviceName == s.DeviceName);
            if (l == null)
            {
                l = new DesktopLayer(this, s);
                Layers.Add(l);
                if (!hiddenAll && !NoIcons) l.Show();
            }
            else if (l.Screen.Bounds != s.Bounds) l.SetScreen(s);
        }
        HideExplorerIcons();
        ReloadLayers(full: true);
        PlaceAll();
    }

    /// <summary>Windows' "Show desktop icons" is off (from the desktop's View menu).</summary>
    bool NoIcons => (View.FolderFlags & 0x1000 /* FWF_NOICONS */) != 0;

    void HideExplorerIcons()
    {
        if (View.Attached && Native.IsWindowVisible(View.ListView)) ShowExplorerList(false);
        // The view around the list draws the wallpaper, so it always stays shown (a crash of an older build may
        // have left it hidden).
        if (View.Attached && View.DefView != IntPtr.Zero && !Native.IsWindowVisible(View.DefView)) Native.ShowWindow(View.DefView, 5);
    }

    void ShowExplorerList(bool show) => Native.ShowWindow(View.ListView, show ? 5 /* SW_SHOWNA */ : 0);

    /// <summary>
    /// Has Explorer's desktop view paint itself again. With its icon list hidden, a game that changes the display
    /// mode can leave its last picture in the view until something repaints it.
    /// </summary>
    void RepaintDesktop()
    {
        if (View.Attached && View.DefView != IntPtr.Zero)
            Native.RedrawWindow(View.DefView, IntPtr.Zero, IntPtr.Zero, 0x1 /* RDW_INVALIDATE */ | 0x4 /* RDW_ERASE */ | 0x80 /* RDW_ALLCHILDREN */ | 0x100 /* RDW_UPDATENOW */);
    }

    /// <summary>The layer mode part of the one-second tick: keep Explorer's list hidden and follow its changes.</summary>
    void TickLayers()
    {
        if (!LayerMode) { if (Layers.Count > 0) EnsureLayers(); return; }
        if (Layers.Count == 0 || Layers.Count != Screen.AllScreens.Length) { EnsureLayers(); return; }
        HideExplorerIcons();
        bool show = !hiddenAll && !NoIcons;
        foreach (var l in Layers)
        {
            if (show && !l.Visible) { l.Show(); l.PlaceAboveDesktop(); }
            else if (!show && l.Visible) l.Hide();
        }
        var now = View.Positions();
        if (!now.SequenceEqual(layerPositions)) ReloadLayers();
    }

    /// <summary>Reads Explorer's list and gives each layer the icons on its monitor.</summary>
    public void ReloadLayers(bool full = false)
    {
        if (!LayerMode || Layers.Count == 0) return;
        if (full) { Keeper.Sync(); dropTargets.Clear(); }
        var items = View.Items();
        // Icons Explorer just bumped and that are about to go back (KeepPositions): keep showing the old picture
        // rather than flash them at the wrong spots.
        if (kept is { } k && items.Any(i => k.TryGetValue(i.Name, out var want) && i.Pos != want && !DesktopView.IsParked(i.Pos)))
            return;
        layerPositions = View.Positions();
        var shelved = new HashSet<string>(Layout.AllShelved(), StringComparer.OrdinalIgnoreCase);
        var visible = items.Where(i => !DesktopView.IsParked(i.Pos) && !shelved.Contains(i.Name)).ToList();
        if (full || visible.Count > 0) Measure(visible);
        var origin = View.Origin;
        var perLayer = Layers.ToDictionary(l => l, _ => new List<LayerIcon>());
        foreach (var it in visible)
        {
            var box = new Rectangle(origin.X + it.Pos.X + boxOffset.X, origin.Y + it.Pos.Y + boxOffset.Y, boxSize.Width, boxSize.Height);
            var center = new Point(box.X + box.Width / 2, box.Y + box.Height / 2);
            var layer = Layers.FirstOrDefault(l => l.Screen.Bounds.Contains(center))
                        ?? Layers.FirstOrDefault(l => l.Screen.Bounds.IntersectsWith(box));
            if (layer == null) continue;
            var b = layer.Screen.Bounds;
            string label = View.Label(it.Index) is { Length: > 0 } t ? t : IconCache.Label(it.Name);
            perLayer[layer].Add(new LayerIcon(it.Name, it.Index, it.Pos, label, box with { X = box.X - b.X, Y = box.Y - b.Y }));
        }
        foreach (var (l, list) in perLayer) l.SetIcons(list);
    }

    /// <summary>Takes Explorer's icon size and icon box from its own list, so the icons sit where Explorer keeps them.</summary>
    void Measure(List<DesktopItem> visible)
    {
        int px = View.IconSize;
        if (px > 0 && px != DesktopIconPx) { DesktopIconPx = px; }
        var sample = visible.FirstOrDefault();
        if (sample == null || View.ItemRect(sample.Index, 1 /* LVIR_ICON */) is not { } icon || icon.Width <= 0) return;
        boxOffset = new Point(icon.X - sample.Pos.X, icon.Y - sample.Pos.Y);
        IconAreaHeight = icon.Height;
        boxSize = new Size(icon.Width, Math.Max(icon.Height, View.Spacing.Height - 13));
    }

    public DesktopLayer? LayerAt(Point screen)
    {
        var h = Native.WindowFromPoint(new Native.POINT { X = screen.X, Y = screen.Y });
        return Layers.FirstOrDefault(l => l.IsHandleCreated && l.Handle == h);
    }

    /// <summary>
    /// The highest of the layers (each sits right above Progman): shelves go right above it. Walks up from Progman,
    /// since a shelf placed before the layers can sit between them and Progman for a moment.
    /// </summary>
    IntPtr DesktopFloor()
    {
        var progman = Native.FindWindow("Progman", null);
        if (Layers.Count == 0 || progman == IntPtr.Zero) return progman;
        var handles = Layers.Where(l => l.IsHandleCreated).Select(l => l.Handle).ToHashSet();
        IntPtr h = progman, floor = progman;
        int found = 0;
        for (int guard = 0; guard < 200 && found < handles.Count; guard++)
        {
            h = GetWindowPrev(h);
            if (h == IntPtr.Zero) break;
            if (handles.Contains(h)) { floor = h; found++; }
        }
        return floor;
    }

    static IntPtr GetWindowPrev(IntPtr h) => GetWindow(h, 3 /* GW_HWNDPREV */);
    [System.Runtime.InteropServices.DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr hwnd, uint cmd);

    public void NoteDesktopPoint(Point p)
    {
        LastDesktopPoint = p;
        lastDesktopMenuAt = p;
    }

    public bool IsDropTarget(string name)
    {
        if (!dropTargets.TryGetValue(name, out var v)) dropTargets[name] = v = ShellOps.IsDropTarget(View, name);
        return v;
    }

    public Bitmap? LinkOverlay(int px)
    {
        if (!linkOverlays.TryGetValue(px, out var b)) linkOverlays[px] = b = ShellOps.LinkOverlay(px);
        return b;
    }

    long cutAt;

    /// <summary>
    /// The clipboard changed: anything copied or cut after a cut replaces it, so the faded icons look normal
    /// again, as in Explorer. The cut's own clipboard change (right after it) is not one of those.
    /// </summary>
    public void ClipboardChanged()
    {
        if (CutNames.Count == 0 || Environment.TickCount64 - cutAt < 1000) return;
        CutNames.Clear();
        foreach (var l in Layers) l.RenderAll();
    }

    public void MarkCut(IEnumerable<string> names)
    {
        CutNames.Clear();
        CutNames.UnionWith(names);
        cutAt = Environment.TickCount64;
        foreach (var l in Layers) l.RenderAll();
    }

    /// <summary>Every desktop item's name now (shelved ones too).</summary>
    public HashSet<string> DesktopNames() => new(View.Items().Select(i => i.Name), StringComparer.OrdinalIgnoreCase);

    /// <summary>After a shell operation (they finish on their own time): read Explorer's list again, twice.</summary>
    public void CheckSoon()
    {
        foreach (int ms in new[] { 300, 1500 })
        {
            var t = new System.Windows.Forms.Timer { Interval = ms };
            t.Tick += (_, _) => { t.Stop(); t.Dispose(); Keeper.Check(); ReloadLayers(); };
            t.Start();
        }
    }

    /// <summary>
    /// Moves desktop icons by a drag's distance. With "Align icons to grid" each lands on the nearest free cell;
    /// icons are kept on the monitor they were dropped on.
    /// </summary>
    public void MoveIcons(List<string> names, int dx, int dy, Point dropAt)
    {
        if (!View.Attached) return;
        var items = View.Items();
        var set = new HashSet<string>(names, StringComparer.OrdinalIgnoreCase);
        var moving = items.Where(i => set.Contains(i.Name) && !DesktopView.IsParked(i.Pos)).ToList();
        var targets = moving.Select(i => new Pt(i.Pos.X + dx, i.Pos.Y + dy)).ToList();
        Place(items, moving, targets, Screen.FromPoint(dropAt).WorkingArea);
    }

    /// <summary>Puts icons at a screen point: the first one centred there, the others in the next free spots.</summary>
    public void PlaceAt(IReadOnlyCollection<string> names, Point screen)
    {
        if (!View.Attached || names.Count == 0) return;
        var items = View.Items();
        var set = new HashSet<string>(names, StringComparer.OrdinalIgnoreCase);
        var moving = items.Where(i => set.Contains(i.Name)).ToList();
        var origin = View.Origin;
        var sp = View.Spacing;
        var first = new Pt(screen.X - origin.X - boxOffset.X - boxSize.Width / 2, screen.Y - origin.Y - boxOffset.Y - IconAreaHeight / 2);
        // Without the grid, the rest go below the first, a column at a time, a cell apart.
        var targets = moving.Select((_, k) => new Pt(first.X + k / 6 * sp.Width, first.Y + k % 6 * sp.Height)).ToList();
        Place(items, moving, targets, Screen.FromPoint(screen).WorkingArea);
    }

    void Place(List<DesktopItem> items, List<DesktopItem> moving, List<Pt> targets, Rectangle work)
    {
        var final = Landing(items, moving, targets, work);
        for (int k = 0; k < moving.Count; k++)
        {
            View.Move(moving[k].Index, final[k]);
            Layout.Home.Remove(moving[k].Name);
        }
        // Explorer keeps moves only once it saves them; a Refresh would otherwise put the icons back.
        View.SaveState();
        ReloadLayers();
    }

    /// <summary>
    /// Where moved icons end up: kept inside the work area, and with grid alignment on, each on the nearest
    /// cell no other icon holds. Used for the drop itself and for its preview while dragging.
    /// </summary>
    List<Pt> Landing(List<DesktopItem> items, List<DesktopItem> moving, List<Pt> targets, Rectangle work)
    {
        var res = new List<Pt>(moving.Count);
        var origin = View.Origin;
        var sp = View.Spacing;
        int w = Math.Max(sp.Width, 1), h = Math.Max(sp.Height, 1);
        var shelved = new HashSet<string>(Layout.AllShelved(), StringComparer.OrdinalIgnoreCase);
        var movingNames = new HashSet<string>(moving.Select(m => m.Name), StringComparer.OrdinalIgnoreCase);
        var taken = new HashSet<Pt>(items.Where(i => !DesktopView.IsParked(i.Pos) && !shelved.Contains(i.Name) && !movingNames.Contains(i.Name))
            .Select(i => IconKeeper.NearestCell(i.Pos, origin, w, h, out _)));
        // Keep each icon's box inside the work area it lands on.
        int minX = work.Left - origin.X - boxOffset.X, maxX = work.Right - origin.X - boxOffset.X - boxSize.Width;
        int minY = work.Top - origin.Y - boxOffset.Y, maxY = work.Bottom - origin.Y - boxOffset.Y - boxSize.Height;
        for (int k = 0; k < moving.Count; k++)
        {
            var p = new Pt(Math.Clamp(targets[k].X, minX, Math.Max(minX, maxX)), Math.Clamp(targets[k].Y, minY, Math.Max(minY, maxY)));
            if (Settings.AlignToGrid)
            {
                var c = IconKeeper.NearestCell(p, origin, w, h, out var area);
                p = IconKeeper.FreeCellNear(c, area, origin, w, h, taken);
                taken.Add(p);
            }
            res.Add(p);
        }
        return res;
    }

    // ---- Drop preview: the cells dragged icons would land on ----------------------------------------------------

    /// <summary>The desktop's items when a drag began (read once, not on every mouse move).</summary>
    List<DesktopItem>? dragItems;
    /// <summary>The cells to highlight, in screen coordinates.</summary>
    public List<Rectangle> DropCells { get; private set; } = [];

    /// <summary>While dragging icons over the desktop: highlights the cells they would land on if dropped now.</summary>
    public void PreviewDrop(List<string> names, int dx, int dy, Point at)
    {
        if (!Settings.AlignToGrid || !LayerMode) { ClearDropPreview(); return; }
        dragItems ??= View.Items();
        var set = new HashSet<string>(names, StringComparer.OrdinalIgnoreCase);
        var moving = dragItems.Where(i => set.Contains(i.Name) && !DesktopView.IsParked(i.Pos)).ToList();
        var final = Landing(dragItems, moving, moving.Select(i => new Pt(i.Pos.X + dx, i.Pos.Y + dy)).ToList(), Screen.FromPoint(at).WorkingArea);
        var origin = View.Origin;
        var cells = final.Select(p => new Rectangle(origin.X + p.X + boxOffset.X, origin.Y + p.Y + boxOffset.Y, boxSize.Width, boxSize.Height)).ToList();
        if (cells.SequenceEqual(DropCells)) return;
        var old = DropCells;
        DropCells = cells;
        foreach (var l in Layers) l.RedrawScreenRects(old.Concat(cells));
    }

    public void ClearDropPreview()
    {
        dragItems = null;
        if (DropCells.Count == 0) return;
        var old = DropCells;
        DropCells = [];
        foreach (var l in Layers) l.RedrawScreenRects(old);
    }

    /// <summary>
    /// The desktop icon that takes drops (a folder, the Recycle Bin, a program) under a screen point, other than
    /// the dragged ones, or null: from the icons Shelves draws, or from Explorer's own list when it draws them.
    /// </summary>
    public string? DropTargetAt(Point screen, IEnumerable<string> dragged)
    {
        if (LayerAt(screen) is { } layer) return layer.DropTargetAt(layer.ToClient(screen), dragged);
        if (!View.Attached || LayerMode) return null;
        int index = View.HitTest(screen);
        if (index < 0) return null;
        var name = View.Items().FirstOrDefault(i => i.Index == index)?.Name;
        if (name == null || dragged.Contains(name, StringComparer.OrdinalIgnoreCase)) return null;
        return IsDropTarget(name) ? name : null;
    }

    /// <summary>Lights up the drop-target icon under a shelf's drag (on the desktop Shelves draws), or nothing.</summary>
    public void ShowDropTargetAt(Point screen, IEnumerable<string> dragged)
    {
        var over = LayerAt(screen);
        foreach (var l in Layers) l.ShowDropTarget(l == over ? l.DropTargetAt(l.ToClient(screen), dragged) : null);
    }

    /// <summary>Our icons dropped onto a folder, the Recycle Bin or a program: the shell does what Explorer would.</summary>
    public void DropOnItem(IntPtr hwnd, List<string> names, string target, Point at, Keys mods)
    {
        using var group = ItemGroup.FromDesktop(View, names);
        if (group == null) return;
        var data = ShellOps.DataObject(hwnd, group);
        var dt = ShellOps.DropTarget(hwnd, target);
        if (data == null || dt == null) return;
        uint keys = 1 /* MK_LBUTTON */ | ((mods & Keys.Control) != 0 ? 8u : 0) | ((mods & Keys.Shift) != 0 ? 4u : 0) | ((mods & Keys.Alt) != 0 ? 32u : 0);
        var p = new Native.POINT { X = at.X, Y = at.Y };
        uint effect = 7; // copy, move, link: the target picks, as with a real drag
        try
        {
            dt.DragEnter(data, keys, p, ref effect);
            if (effect == 0) { dt.DragLeave(); return; }
            // A real drag reports a move over the target before the drop; some targets decide only then.
            effect = 7;
            dt.DragOver(keys, p, ref effect);
            if (effect == 0) { dt.DragLeave(); return; }
            dt.Drop(data, keys & ~1u, p, ref effect);
        }
        catch (System.Runtime.InteropServices.COMException ex) { Log.Error(ex); }
        CheckSoon();
    }

    string? tipKey;
    (string? format, string? name) tipText;

    /// <summary>
    /// What a drop of our icons on a target would do, worded as Windows words it beside a drag ("Move to Recycle
    /// Bin", "Copy to Photos", "Open with Paint"), or nulls when there is no target. The shell's own drop target
    /// is asked, so it matches what the drop will do; the answer is kept until the target or keys change.
    /// </summary>
    public (string? format, string? name) DropTip(IntPtr hwnd, List<string> names, string? target, Keys mods)
    {
        if (target == null) { tipKey = null; return (null, null); }
        mods &= Keys.Control | Keys.Shift | Keys.Alt;
        string key = target + "|" + mods + "|" + string.Join("|", names);
        if (key == tipKey) return tipText;
        tipKey = key;
        tipText = (null, null);
        using var group = ItemGroup.FromDesktop(View, names);
        if (group == null) return tipText;
        var data = ShellOps.DataObject(hwnd, group);
        var dt = ShellOps.DropTarget(hwnd, target);
        if (data == null || dt == null) return tipText;
        uint keys = 1 | ((mods & Keys.Control) != 0 ? 8u : 0) | ((mods & Keys.Shift) != 0 ? 4u : 0) | ((mods & Keys.Alt) != 0 ? 32u : 0);
        uint effect = 7;
        try
        {
            dt.DragEnter(data, keys, new Native.POINT(), ref effect);
            dt.DragLeave();
        }
        catch (System.Runtime.InteropServices.COMException) { return tipText; }
        bool folder = target.StartsWith("::") || Directory.Exists(target);
        string? format = (effect & 2) != 0 ? "DropMove" : (effect & 1) != 0 ? folder ? "DropCopy" : "DropOpen" : (effect & 4) != 0 ? "DropLink" : null;
        tipText = format == null ? (null, null) : (L.T(format), ShellOps.DisplayName(target));
        return tipText;
    }

    /// <summary>
    /// New items (from New, Paste, or files dropped on the desktop) appear where it happened. The shell makes them
    /// on its own time, so this watches for them for a few seconds. A new one Explorer wants a name for gets our
    /// name box, since Explorer's own one would open in its hidden list.
    /// </summary>
    public void PlaceNew(HashSet<string> before, Point screen, bool rename, int waitMs = 4000)
    {
        CutNames.Clear();
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var t = new System.Windows.Forms.Timer { Interval = 120 };
        t.Tick += (_, _) =>
        {
            if (sw.ElapsedMilliseconds > waitMs || !View.Attached) { t.Stop(); t.Dispose(); ReloadLayers(); return; }
            var added = DesktopNames().Where(n => !before.Contains(n)).ToList();
            if (added.Count == 0) return;
            t.Stop();
            t.Dispose();
            Keeper.Sync();
            PlaceAt(added, screen);
            if (rename && added.Count == 1 && View.Renaming)
            {
                View.CancelEdit();
                var layer = Layers.FirstOrDefault(l => l.Icons.Any(i => string.Equals(i.Name, added[0], StringComparison.OrdinalIgnoreCase)));
                layer?.BeginRename(added[0]);
            }
        };
        t.Start();
    }

    /// <summary>Shown after the mouse draws a box on the desktop with the right button.</summary>
    public void OfferNewShelf(Rectangle r, Point at, Action closed) => OnBoxDrawn(r, at, closed);

    /// <summary>A copy is about to happen (Ctrl+C): cut icons look normal again at once, not when the copy lands.</summary>
    public void ClearCut()
    {
        if (CutNames.Count == 0) return;
        CutNames.Clear();
        foreach (var l in Layers) l.RenderAll();
    }

    /// <summary>Where each visible (not shelved) desktop icon is now, by name.</summary>
    /// <summary>Positions being kept after a desktop-menu command (see <see cref="KeepPositions"/>), or null.</summary>
    Dictionary<string, Pt>? kept;

    bool? binEmpty;

    /// <summary>
    /// The Recycle Bin's icon shows whether it is empty, but it is not a file, so no folder watcher sees it change.
    /// Asked each second; when it turns empty or full, its icon is read again and redrawn.
    /// </summary>
    void CheckRecycleBin()
    {
        var empty = ShellOps.RecycleBinEmpty();
        if (empty == null || empty == binEmpty) return;
        bool first = binEmpty == null;
        binEmpty = empty;
        if (first) return;
        IconCache.Forget(ShellOps.RecycleBinName);
        foreach (var l in Layers) l.RenderAll();
        foreach (var w in Windows) w.Repaint();
    }

    public Dictionary<string, Pt> VisiblePositions()
    {
        var shelved = new HashSet<string>(Layout.AllShelved(), StringComparer.OrdinalIgnoreCase);
        return View.Items().Where(i => !DesktopView.IsParked(i.Pos) && !shelved.Contains(i.Name))
            .GroupBy(i => i.Name, StringComparer.OrdinalIgnoreCase)
            .ToDictionary(g => g.Key, g => g.First().Pos, StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>For a while, puts back any of these icons that Explorer moves (it reloads its list on Refresh).</summary>
    public void KeepPositions(Dictionary<string, Pt> positions, int ms)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var t = new System.Windows.Forms.Timer { Interval = 40 };
        kept = positions;
        t.Tick += (_, _) =>
        {
            if (sw.ElapsedMilliseconds > ms || !View.Attached)
            {
                t.Stop(); t.Dispose();
                if (kept == positions) kept = null;
                ReloadLayers();
                return;
            }
            bool moved = false;
            var shelved = new HashSet<string>(Layout.AllShelved(), StringComparer.OrdinalIgnoreCase);
            foreach (var it in View.Items())
            {
                // Not one of them, already in place, or shelved since (the shelf hides it).
                if (!positions.TryGetValue(it.Name, out var want) || it.Pos == want || shelved.Contains(it.Name)) continue;
                View.Move(it.Index, want);
                moved = true;
            }
            if (moved) { View.SaveState(); ReloadLayers(); }
        };
        t.Start();
    }

    public void SetShowGridSlots(bool on)
    {
        Settings.ShowGridSlots = on;
        SaveSettings();
    }

    /// <summary>Grid slots are drawn: icons are being moved, the option is on, and so is snapping to the grid.</summary>
    public bool GridSlotsShown => movingIcons && Settings.ShowGridSlots && Settings.AlignToGrid && LayerMode;
    bool movingIcons;

    /// <summary>Icons started or stopped moving (a drag on the desktop or out of a shelf): the slots come and go with it.</summary>
    public void SetMovingIcons(bool on)
    {
        if (movingIcons == on) return;
        movingIcons = on;
        if (!on) ClearDropPreview();
        if (Settings.ShowGridSlots && Settings.AlignToGrid) foreach (var l in Layers) l.RenderAll();
    }

    /// <summary>
    /// Every grid cell on a monitor's work area, as icon boxes in screen coordinates: the same cells
    /// <see cref="IconKeeper.NearestCell"/> snaps icons to.
    /// </summary>
    public List<Rectangle> GridSlots(Screen screen)
    {
        var res = new List<Rectangle>();
        if (!View.Attached) return res;
        var origin = View.Origin;
        var sp = View.Spacing;
        int w = Math.Max(sp.Width, 1), h = Math.Max(sp.Height, 1);
        var area = screen.WorkingArea;
        int x0 = area.Left - origin.X + 11, y0 = area.Top - origin.Y + 2;
        int cols = Math.Max(1, (area.Width - 11) / w), rows = Math.Max(1, (area.Height - 2) / h);
        for (int c = 0; c < cols; c++)
            for (int r = 0; r < rows; r++)
                res.Add(new Rectangle(origin.X + x0 + c * w + boxOffset.X, origin.Y + y0 + r * h + boxOffset.Y, boxSize.Width, boxSize.Height));
        return res;
    }

    /// <summary>The setting changed (tray menu or settings).</summary>
    public void SetDrawDesktop(bool on)
    {
        Settings.DrawDesktop = on;
        SaveSettings();
        EnsureLayers();
        if (!on) RefreshIconRects();
    }

    /// <summary>A crash or a kill must never leave the desktop without icons: show Explorer's list again (no COM).</summary>
    public static void EmergencyShowIcons()
    {
        try
        {
            var progman = Native.FindWindow("Progman", null);
            var dv = Native.FindWindowEx(progman, IntPtr.Zero, "SHELLDLL_DefView", null);
            var lv = dv == IntPtr.Zero ? IntPtr.Zero : Native.FindWindowEx(dv, IntPtr.Zero, "SysListView32", null);
            if (dv != IntPtr.Zero) Native.ShowWindow(dv, 5);
            if (lv != IntPtr.Zero) Native.ShowWindow(lv, 5);
        }
        catch { }
    }
}
