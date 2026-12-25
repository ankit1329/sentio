# Writes the licence texts of every crate that goes into the Windows build to one file.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
$used = cargo tree --target x86_64-pc-windows-msvc --edges normal --prefix none --format '{p}' --locked |
    ForEach-Object { if ($_ -match '^(\S+) v(\S+)') { "$($Matches[1]) $($Matches[2])" } } | Sort-Object -Unique
$text = foreach ($p in $meta.packages | Where-Object { $_.source -and "$($_.name) $($_.version)" -in $used } | Sort-Object name) {
    '=' * 80
    "$($p.name) $($p.version)  |  $($p.license)  |  $($p.repository)"
    '=' * 80
    $files = Get-ChildItem (Split-Path $p.manifest_path) -File | Where-Object Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)'
    if ($files) { $files | ForEach-Object { Get-Content $_ -Raw } } else { "(No licence file in the package; it is published under $($p.license).)" }
}
$text | Set-Content $Out -Encoding utf8
"$(@($used).Count) crates, $([int]((Get-Item $Out).Length / 1KB)) KB"
