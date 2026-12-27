# Original, scalable desktop mark (candlestick-integrated rising-slant LC monogram — B2).
# Re-run on Windows to regenerate both assets.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$brand = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\assets\brand')).Path
function New-RoundedPath([float]$X, [float]$Y, [float]$W, [float]$H, [float]$R) {
    $path = [Drawing.Drawing2D.GraphicsPath]::new()
    $d = 2 * $R
    $path.AddArc($X, $Y, $d, $d, 180, 90)
    $path.AddArc($X+$W-$d, $Y, $d, $d, 270, 90)
    $path.AddArc($X+$W-$d, $Y+$H-$d, $d, $d, 0, 90)
    $path.AddArc($X, $Y+$H-$d, $d, $d, 90, 90)
    $path.CloseFigure()
    return $path
}
function New-ChartMark([int]$Size) {
    $bitmap = [Drawing.Bitmap]::new($Size, $Size)
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($Size / 256.0, $Size / 256.0)
    $base = New-RoundedPath 6 6 244 244 54
    $bg = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(11, 11, 13))
    $g.FillPath($bg, $base)

    $white = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(255, 255, 255))
    # Chunky geometric "L" (axis).
    $g.FillPolygon($white, [Drawing.PointF[]]@(
        [Drawing.PointF]::new(30, 72), [Drawing.PointF]::new(64, 72),
        [Drawing.PointF]::new(64, 148), [Drawing.PointF]::new(106, 148),
        [Drawing.PointF]::new(106, 184), [Drawing.PointF]::new(30, 184)
    ))
    # Chunky rising slanted "C".
    $g.FillPolygon($white, [Drawing.PointF[]]@(
        [Drawing.PointF]::new(164, 72), [Drawing.PointF]::new(228, 72),
        [Drawing.PointF]::new(215, 104), [Drawing.PointF]::new(182, 104),
        [Drawing.PointF]::new(163, 152), [Drawing.PointF]::new(206, 152),
        [Drawing.PointF]::new(193, 184), [Drawing.PointF]::new(120, 184)
    ))

    # Bullish emerald-mint (#26A69A) candlestick inside the L (optical wick hint for small sizes).
    $mint = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(38, 166, 154))
    $wickW = [Math]::Max(10.0, 256.0 / $Size)
    $g.FillRectangle($mint, [float](92.0 - $wickW / 2.0), [float]60, [float]$wickW, [float]76)
    $g.FillRectangle($mint, [float]78, [float]76, [float]28, [float]44)

    $mint.Dispose()
    $white.Dispose()
    $g.Dispose()
    $base.Dispose()
    $bg.Dispose()
    $stream = [IO.MemoryStream]::new()
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    $png = $stream.ToArray()
    $stream.Dispose()
    return ,$png
}
[IO.File]::WriteAllBytes((Join-Path $brand 'local-charts.png'), (New-ChartMark 256))
$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
$images = [Collections.Generic.List[byte[]]]::new()
$file = [IO.BinaryWriter]::new([IO.File]::Create((Join-Path $brand 'local-charts.ico')))
try {
    $file.Write([uint16]0)
    $file.Write([uint16]1)
    $file.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    foreach ($size in $sizes) {
        $image = New-ChartMark $size
        $images.Add($image)
        $file.Write([byte]($size % 256))
        $file.Write([byte]($size % 256))
        $file.Write([uint16]0)
        $file.Write([uint16]1)
        $file.Write([uint16]32)
        $file.Write([uint32]$image.Length)
        $file.Write([uint32]$offset)
        $offset += $image.Length
    }
    foreach ($image in $images) { $file.Write($image) }
} finally { $file.Dispose() }
