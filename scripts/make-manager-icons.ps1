# Generates the Windows manager icons from the same mark as branding/mark.svg.
# No SVG renderer is required: the geometry is redrawn with System.Drawing at
# each target size, then packed into a PNG-based ICO (Vista and later).
param(
    [string]$OutDir = (Join-Path $PSScriptRoot '..\manager\src-tauri\icons')
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

function New-RoundedRectPath([single]$x, [single]$y, [single]$w, [single]$h, [single]$radius) {
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $d = [math]::Max(1.0, $radius * 2)
    $path.AddArc($x, $y, $d, $d, 180, 90)
    $path.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $path.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
    $path.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}

function New-MarkBitmap([int]$Size) {
    $bmp = [System.Drawing.Bitmap]::new($Size, $Size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.Clear([System.Drawing.Color]::Transparent)

    $scale = $Size / 64.0
    $radius = 14.0 * $scale

    $bgPath = New-RoundedRectPath 0 0 $Size $Size $radius
    $bgBrush = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml('#071426'))
    $g.FillPath($bgBrush, $bgPath)

    $inset = [single](0.75 * $scale)
    $borderPath = New-RoundedRectPath $inset $inset ($Size - 2 * $inset) ($Size - 2 * $inset) ([single]([math]::Max(1.0, $radius - $inset)))
    $borderColor = [System.Drawing.Color]::FromArgb(90, 22, 119, 255)
    $borderPen = [System.Drawing.Pen]::new($borderColor, [single](1.0 * $scale))
    $g.DrawPath($borderPen, $borderPath)

    $stroke = [single](4.5 * $scale)
    $electric = [System.Drawing.Pen]::new([System.Drawing.ColorTranslator]::FromHtml('#1677FF'), $stroke)
    $electric.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $electric.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $electric.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round

    $cyan = [System.Drawing.Pen]::new([System.Drawing.ColorTranslator]::FromHtml('#00C2D7'), $stroke)
    $cyan.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $cyan.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $cyan.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round

    $p1 = @(
        ([System.Drawing.PointF]::new((18 * $scale), (44 * $scale))),
        ([System.Drawing.PointF]::new((18 * $scale), (22 * $scale))),
        ([System.Drawing.PointF]::new((32 * $scale), (34 * $scale))),
        ([System.Drawing.PointF]::new((32 * $scale), (22 * $scale)))
    )
    $g.DrawLines($electric, $p1)

    $p2 = @(
        ([System.Drawing.PointF]::new((32 * $scale), (34 * $scale))),
        ([System.Drawing.PointF]::new((46 * $scale), (22 * $scale))),
        ([System.Drawing.PointF]::new((46 * $scale), (44 * $scale)))
    )
    $g.DrawLines($cyan, $p2)

    $dot = [single](3.2 * $scale)
    $cyanBrush = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml('#00C2D7'))
    $electricBrush = [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml('#1677FF'))
    $g.FillEllipse($cyanBrush, [single]((18 * $scale) - $dot), [single]((22 * $scale) - $dot), ($dot * 2), ($dot * 2))
    $g.FillEllipse($electricBrush, [single]((46 * $scale) - $dot), [single]((44 * $scale) - $dot), ($dot * 2), ($dot * 2))

    $g.Dispose()
    $bgBrush.Dispose()
    $bgPath.Dispose()
    $borderPen.Dispose()
    $borderPath.Dispose()
    $electric.Dispose()
    $cyan.Dispose()
    $cyanBrush.Dispose()
    $electricBrush.Dispose()
    return $bmp
}

function Get-PngBytes([System.Drawing.Bitmap]$Bitmap) {
    $stream = New-Object System.IO.MemoryStream
    $Bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    $bytes = $stream.ToArray()
    $stream.Dispose()
    return $bytes
}

if (-not (Test-Path $OutDir)) {
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
}

# Standalone PNGs expected by tauri.conf.json.
$pngTargets = @(
    @{ Size = 32; Name = '32x32.png' },
    @{ Size = 128; Name = '128x128.png' },
    @{ Size = 256; Name = '128x128@2x.png' }
)
foreach ($target in $pngTargets) {
    $bmp = New-MarkBitmap $target.Size
    $bmp.Save((Join-Path $OutDir $target.Name), [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    Write-Host "wrote $($target.Name)"
}

# Multi-size ICO with PNG payloads. The file is assembled in memory with
# explicit Array::Copy calls: BinaryWriter's array overload is easy to get
# wrong from PowerShell, and an ICO with truncated payloads looks valid in a
# hex dump until Windows tries to load it.
$icoSizes = @(16, 32, 48, 256)
$payloads = New-Object 'System.Collections.Generic.List[byte[]]'
foreach ($size in $icoSizes) {
    $bmp = New-MarkBitmap $size
    $payloads.Add((Get-PngBytes $bmp))
    $bmp.Dispose()
}

$icoPath = Join-Path $OutDir 'icon.ico'
$headerStream = New-Object System.IO.MemoryStream
$writer = New-Object System.IO.BinaryWriter($headerStream)
$writer.Write([UInt16]0)
$writer.Write([UInt16]1)
$writer.Write([UInt16]$icoSizes.Count)
$offset = 6 + (16 * $icoSizes.Count)
for ($i = 0; $i -lt $icoSizes.Count; $i++) {
    $size = $icoSizes[$i]
    $bytes = $payloads[$i]
    $dim = if ($size -ge 256) { 0 } else { $size }
    $writer.Write([byte]$dim)
    $writer.Write([byte]$dim)
    $writer.Write([byte]0)
    $writer.Write([byte]0)
    $writer.Write([UInt16]1)
    $writer.Write([UInt16]32)
    $writer.Write([UInt32]$bytes.Length)
    $writer.Write([UInt32]$offset)
    $offset += $bytes.Length
}
$writer.Flush()
$header = $headerStream.ToArray()
$writer.Dispose()
$headerStream.Dispose()

$total = $header.Length
foreach ($bytes in $payloads) { $total += $bytes.Length }
$all = New-Object byte[] $total
[Array]::Copy($header, 0, $all, 0, $header.Length)
$position = $header.Length
foreach ($bytes in $payloads) {
    [Array]::Copy($bytes, 0, $all, $position, $bytes.Length)
    $position += $bytes.Length
}
[System.IO.File]::WriteAllBytes($icoPath, $all)
Write-Host "wrote icon.ico ($((Get-Item $icoPath).Length) bytes)"
