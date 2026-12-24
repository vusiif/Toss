# Derive the required standalone copies from the source inventory in both tools.
function Get-VendoredLicenseFiles {
    param([string[]]$Paths)

    # These native trees have alternative filenames for the applicable license.
    $alternatives = @{
        'libarchive' = @('COPYING')
        'zlib'       = @('LICENSE', 'COPYING')
        'xz'         = @('COPYING.0BSD', 'COPYING')
        'ffmpeg'     = @('COPYING.LGPLv2.1', 'COPYING', 'LICENSE.md')
    }
    $roots = @{}
    foreach ($path in $Paths) {
        if ($path -cnotmatch '^third_party/([^/]+)/(.+)$') { continue }
        $lib = $Matches[1]
        $leaf = $Matches[2]
        if (-not $roots.ContainsKey($lib)) { $roots[$lib] = [System.Collections.Generic.List[string]]::new() }
        if ($leaf -match '^(LICENSE|COPYING|NOTICE)[^/]*$') { $roots[$lib].Add($leaf) }
    }
    foreach ($lib in ($roots.Keys | Sort-Object)) {
        $files = $roots[$lib]
        if ($alternatives.ContainsKey($lib)) {
            $names = $alternatives[$lib]
            $hit = $names | Where-Object { $files -ccontains $_ } | Select-Object -First 1
            if (-not $hit) { throw "third_party/$lib is missing its required license ($($names -join ' / '))" }
            "third_party/$lib/$hit"
            continue
        }
        if ($lib -eq 'toss-sheet') {
            # Toss adaptations and upstream xleak carry separate notices.
            foreach ($required in @('LICENSE', 'LICENSE-MIT')) {
                if ($files -cnotcontains $required) { throw "Missing required license third_party/$lib/$required" }
            }
        }
        if (-not ($files -match '^(LICENSE|COPYING)')) { throw "third_party/$lib has no root license file (COPYING* or LICENSE*)" }
        foreach ($name in ($files | Sort-Object)) { "third_party/$lib/$name" }
    }
}
