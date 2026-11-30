using System.Drawing.Imaging;

namespace Shelves.UI.Shelf;

/// <summary>
/// The icon that follows the mouse while icons are dragged out of a shelf by Shelves itself (to the desktop or
/// another shelf). Click-through, so the window under the mouse is always the real target.
/// </summary>
sealed class DragGhost : Form
{
    readonly Bitmap image;
    readonly Point hotspot;

    /// <summary>A ready picture, with the point of it that sits under the mouse.</summary>
    public DragGhost(Bitmap picture, Point hotspot)
    {
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.Manual;
        TopMost = true;
        image = picture;
        this.hotspot = hotspot;
    }

    public DragGhost(IReadOnlyList<string> names, int px, float s)
    {
        FormBorderStyle = FormBorderStyle.None;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.Manual;
        TopMost = true;
        int pad = (int)(6 * s);
        int extra = Math.Min(names.Count - 1, 2) * (int)(6 * s);
        image = new Bitmap(px + pad * 2 + extra, px + pad * 2 + extra, PixelFormat.Format32bppPArgb);
        using (var g = Graphics.FromImage(image))
        {
            g.InterpolationMode = System.Drawing.Drawing2D.InterpolationMode.HighQualityBicubic;
            // Up to three icons fanned out, the first on top, about two thirds opaque.
            using var fade = new ImageAttributes();
            fade.SetColorMatrix(new ColorMatrix { Matrix33 = 0.7f });
            for (int i = Math.Min(names.Count, 3) - 1; i >= 0; i--)
            {
                var icon = IconCache.Get(names[i], px);
                if (icon == null) continue;
                int off = i * (int)(6 * s);
                g.DrawImage(icon, new Rectangle(pad + off, pad + off, px, px), 0, 0, icon.Width, icon.Height, GraphicsUnit.Pixel, fade);
            }
        }
        hotspot = new Point(px / 2 + pad, px / 2 + pad);
    }

    protected override CreateParams CreateParams
    {
        get
        {
            var cp = base.CreateParams;
            // Tool window, layered, click-through (so hit tests see what is under it), never activated.
            cp.ExStyle |= 0x80 | 0x80000 | 0x20 | 0x08000000;
            return cp;
        }
    }

    protected override bool ShowWithoutActivation => true;

    Bitmap? withTip;
    string? tip;
    Point at;

    public void MoveTo(Point screen)
    {
        at = screen;
        if (!Visible) Show();
        Native.PushLayered(Handle, withTip ?? image, screen.X - hotspot.X, screen.Y - hotspot.Y);
    }

    /// <summary>
    /// The note beside the mouse that says what a drop does, as Windows shows it ("Move to Recycle Bin"), with the
    /// target's name in blue; null for none. <paramref name="format"/> holds {0} where the name goes.
    /// </summary>
    public void SetTip(string? format, string? name)
    {
        string? key = format == null ? null : format + "|" + name;
        if (key == tip) return;
        tip = key;
        withTip?.Dispose();
        withTip = format == null ? null : Compose(format, name ?? "");
        if (Visible) MoveTo(at);
    }

    Bitmap Compose(string format, string name)
    {
        float s = DeviceDpi / 96f;
        int i = format.IndexOf("{0}", StringComparison.Ordinal);
        string before = i < 0 ? format : format[..i], after = i < 0 ? "" : format[(i + 3)..];
        if (i < 0) name = "";
        using var font = new Font("Segoe UI", 12f * s, GraphicsUnit.Pixel);
        var flags = TextFormatFlags.NoPadding | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix;
        var big = new Size(int.MaxValue, int.MaxValue);
        int w1 = before.Length > 0 ? TextRenderer.MeasureText(before, font, big, flags).Width : 0;
        int w2 = name.Length > 0 ? TextRenderer.MeasureText(name, font, big, flags).Width : 0;
        int w3 = after.Length > 0 ? TextRenderer.MeasureText(after, font, big, flags).Width : 0;
        int th = TextRenderer.MeasureText("Ag", font, big, flags).Height;
        int pad = (int)Math.Round(4 * s), arrow = (int)Math.Round(10 * s), gap = (int)Math.Round(5 * s);
        int tw = pad + arrow + gap + w1 + w2 + w3 + pad + (int)Math.Round(2 * s), tht = th + pad * 2 - (int)Math.Round(2 * s);
        // Right of the mouse and a little below it, where Windows puts its own.
        int tx = hotspot.X + (int)Math.Round(14 * s), ty = hotspot.Y + (int)Math.Round(2 * s);
        var bmp = new Bitmap(Math.Max(image.Width, tx + tw), Math.Max(image.Height, ty + tht), PixelFormat.Format32bppPArgb);
        using var g = Graphics.FromImage(bmp);
        g.DrawImage(image, 0, 0, image.Width, image.Height);
        var box = new Rectangle(tx, ty, tw - 1, tht - 1);
        using (var fill = new SolidBrush(Color.White)) g.FillRectangle(fill, box);
        using (var edge = new Pen(Color.FromArgb(118, 118, 118))) g.DrawRectangle(edge, box);
        // A small arrow, as Windows draws for a move.
        int ax = tx + pad, ay = ty + tht / 2;
        g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
        using (var pen = new Pen(Color.FromArgb(40, 40, 40), Math.Max(1f, s)))
        {
            g.DrawLine(pen, ax, ay, ax + arrow, ay);
            g.DrawLine(pen, ax + arrow - arrow * 0.4f, ay - arrow * 0.4f, ax + arrow, ay);
            g.DrawLine(pen, ax + arrow - arrow * 0.4f, ay + arrow * 0.4f, ax + arrow, ay);
        }
        g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.None;
        int x = ax + arrow + gap, y = ty + (tht - th) / 2;
        var dark = Color.FromArgb(30, 30, 30);
        var blue = Color.FromArgb(0, 51, 153);
        // GDI text over the white box: the box is opaque, so the text keeps it whole.
        if (w1 > 0) TextRenderer.DrawText(g, before, font, new Point(x, y), dark, Color.White, flags);
        if (w2 > 0) TextRenderer.DrawText(g, name, font, new Point(x + w1, y), blue, Color.White, flags);
        if (w3 > 0) TextRenderer.DrawText(g, after, font, new Point(x + w1 + w2, y), dark, Color.White, flags);
        g.Flush();
        // GDI leaves alpha at zero where it drew: the box is fully opaque, so set it back.
        var data = bmp.LockBits(box with { Width = box.Width + 1, Height = box.Height + 1 }, ImageLockMode.ReadWrite, PixelFormat.Format32bppPArgb);
        try
        {
            unsafe
            {
                for (int r = 0; r < data.Height; r++)
                {
                    var row = (byte*)data.Scan0 + r * data.Stride;
                    for (int c = 0; c < data.Width; c++) row[c * 4 + 3] = 255;
                }
            }
        }
        finally { bmp.UnlockBits(data); }
        return bmp;
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) { image.Dispose(); withTip?.Dispose(); }
        base.Dispose(disposing);
    }
}
