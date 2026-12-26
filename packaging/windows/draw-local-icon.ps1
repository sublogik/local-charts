# Original, scalable desktop mark. Re-run on Windows to regenerate both assets.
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
    $g.ScaleTransform($Size / 256.0, $Size / 256.0)
    $base = New-RoundedPath 4 4 248 248 55
    $brush = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(19,26,32))
    $edge = [Drawing.Pen]::new([Drawing.Color]::FromArgb(63,79,87), 4)
    $g.FillPath($brush, $base)
    $g.DrawPath($edge, $base)
    $mint = [Drawing.Color]::FromArgb(83,225,182)
    $ink = [Drawing.Color]::FromArgb(239,247,246)
    # The axes have equal arms and a 168 x 168 ink box (44..212).
    # The usable square is 144 x 144, from (68,44) to (212,188).
    # Centring a 108 x 108 candle group in it leaves 18 on every edge.
    $axis = [Drawing.Pen]::new($ink, 24)
    $axis.LineJoin = 'Round'
    $axis.StartCap = $axis.EndCap = 'Round'
    $g.DrawLines($axis, [Drawing.PointF[]]@(
        [Drawing.PointF]::new(56,56), [Drawing.PointF]::new(56,200), [Drawing.PointF]::new(200,200)
    ))
    # 5:3 rise, 12 units of negative space between bodies and 12 units
    # of exposed wick above and below. Optical hints keep the stem at small sizes.
    $stem = [Math]::Max(10.0, 240.0 / $Size)
    for ($i = 0; $i -lt 3; $i++) {
        $x = 100 + 40 * $i
        $y = 140 - 24 * $i
        $brush.Color = $mint
        $wick = New-RoundedPath ($x - $stem/2) ($y - 30) $stem 60 ($stem/2)
        $body = New-RoundedPath ($x - 14) ($y - 18) 28 36 5
        $g.FillPath($brush, $wick)
        $g.FillPath($brush, $body)
        $wick.Dispose()
        $body.Dispose()
    }
    $g.Dispose()
    $base.Dispose()
    $brush.Dispose()
    $edge.Dispose()
    $axis.Dispose()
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
