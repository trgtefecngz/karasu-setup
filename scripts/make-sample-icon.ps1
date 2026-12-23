# Draws sample\res\sample.ico: two layered pages in the Karasu colours.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$out = Join-Path (Split-Path -Parent $PSScriptRoot) 'sample\res\sample.ico'
$pngs = foreach ($size in 16, 24, 32, 48, 256) {
    $bmp = New-Object Drawing.Bitmap $size, $size
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.ScaleTransform($size / 32, $size / 32)
    foreach ($r in @(4, 3, 18, 22, '#0c7c94'), @(10, 8, 18, 21, '#22d3ee')) {
        $p = New-Object Drawing.Drawing2D.GraphicsPath
        $x, $y, $w, $h = $r[0..3]
        $p.AddArc($x, $y, 6, 6, 180, 90); $p.AddArc($x + $w - 6, $y, 6, 6, 270, 90)
        $p.AddArc($x + $w - 6, $y + $h - 6, 6, 6, 0, 90); $p.AddArc($x, $y + $h - 6, 6, 6, 90, 90)
        $p.CloseFigure()
        $g.FillPath((New-Object Drawing.SolidBrush ([Drawing.ColorTranslator]::FromHtml($r[4]))), $p)
    }
    $g.FillEllipse((New-Object Drawing.SolidBrush ([Drawing.ColorTranslator]::FromHtml('#fb923c'))), 16, 15, 6, 6)
    $g.Dispose()
    $m = New-Object IO.MemoryStream
    $bmp.Save($m, [Drawing.Imaging.ImageFormat]::Png)
    , @($size, $m.ToArray())
}
$f = New-Object IO.BinaryWriter ([IO.File]::Create($out))
$f.Write([uint16]0); $f.Write([uint16]1); $f.Write([uint16]$pngs.Count)
$at = 6 + 16 * $pngs.Count
foreach ($p in $pngs) {
    $f.Write([byte]($p[0] % 256)); $f.Write([byte]($p[0] % 256)); $f.Write([uint16]0)
    $f.Write([uint16]1); $f.Write([uint16]32); $f.Write([uint32]$p[1].Length); $f.Write([uint32]$at)
    $at += $p[1].Length
}
foreach ($p in $pngs) { $f.Write([byte[]]$p[1]) }
$f.Close()
