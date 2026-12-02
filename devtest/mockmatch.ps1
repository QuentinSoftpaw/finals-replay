# Scripted fake "match" laid out in the HUD profile's regions, for end-to-end tests.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$form = New-Object Windows.Forms.Form
$form.Text = "MockMatch"
$form.FormBorderStyle = 'None'
$form.StartPosition = 'Manual'
$form.Location = New-Object Drawing.Point(0, 0)
$form.Size = New-Object Drawing.Size(1920, 1080)
$form.BackColor = [Drawing.Color]::FromArgb(35, 45, 55)
$sw = [Diagnostics.Stopwatch]::StartNew()
$big = New-Object Drawing.Font("Segoe UI", 40, [Drawing.FontStyle]::Bold)
$mid = New-Object Drawing.Font("Segoe UI", 24, [Drawing.FontStyle]::Bold)
$sm = New-Object Drawing.Font("Segoe UI", 15, [Drawing.FontStyle]::Bold)
$W = [Drawing.Brushes]::White
$form.Add_Paint({
    param($s, $e)
    $g = $e.Graphics
    $g.TextRenderingHint = 'AntiAliasGridFit'
    $t = $sw.Elapsed.TotalSeconds
    # moving block so frames always change
    $g.FillRectangle([Drawing.Brushes]::SlateGray, [int](($t * 300) % 1920), 600, 120, 120)
    $inMatch = ($t -ge 8 -and $t -lt 60) -or ($t -ge 70 -and $t -lt 100)
    if ($t -lt 5 -or $t -ge 104) {
        $x = 120
        foreach ($w in @("PLAY", "LOCKER", "STORE", "CAREER", "CONTRACTS")) { $g.DrawString($w, $mid, $W, $x, 40); $x += 260 }
        return
    }
    if ($t -ge 5 -and $t -lt 8) { $g.DrawString("WORLD TOUR", $mid, $W, 840, 300); $g.DrawString("ROUND 1", $big, $W, 820, 380) }
    if ($t -ge 64 -and $t -lt 70) { $g.DrawString("ROUND 2", $big, $W, 820, 380) }
    if ($t -ge 60 -and $t -lt 64) { $g.DrawString("QUALIFIED", $big, [Drawing.Brushes]::Gold, 780, 420) }
    if ($t -ge 100 -and $t -lt 104) { $g.DrawString("TEAM ELIMINATED", $big, [Drawing.Brushes]::OrangeRed, 680, 420) }
    if ($inMatch -and -not ($t -ge 45 -and $t -lt 49)) {
        $secs = [int](900 - $t)
        $g.DrawString(("{0}:{1:00}" -f [math]::Floor($secs / 60), ($secs % 60)), $mid, $W, 905, 20)
    }
    function KF($killer, $victim) {
        $g.DrawString($killer, $sm, $W, 1420, 70)
        $g.FillRectangle([Drawing.Brushes]::Orange, 1560, 76, 60, 18)
        $g.DrawString($victim, $sm, $W, 1650, 70)
    }
    if ($t -ge 15 -and $t -lt 20) { KF "Ranger" "Victim99" }
    if ($t -ge 15 -and $t -lt 17) { $g.DrawString("ELIMINATED VICTIM99", $mid, [Drawing.Brushes]::Gold, 760, 640) }
    if ($t -ge 30 -and $t -lt 38) { $g.DrawString("ELIMINATED BY BADGUY", $mid, $W, 740, 450); $g.DrawString(("RESPAWNING IN {0}" -f [int](38 - $t)), $sm, $W, 840, 520) }
    if ($t -ge 31 -and $t -lt 36) { KF "BadGuy" "Ranger" }
    if ($t -ge 80 -and $t -lt 85) { KF "Ranger" "Another1" }
    if ($t -ge 45 -and $t -lt 49) {
        # Scoreboard: player has 2 elims (one more than shown in killfeed so far)
        $g.FillRectangle((New-Object Drawing.SolidBrush([Drawing.Color]::FromArgb(20, 22, 28))), 200, 150, 1520, 700)
        $g.DrawString('$12,500', $mid, [Drawing.Brushes]::Gold, 260, 200)
        $hx = @{ "ELIMS" = 900; "ASSISTS" = 1040; "DEATHS" = 1200; "REVIVES" = 1350; "COMBAT" = 1500 }
        foreach ($k in $hx.Keys) { $g.DrawString($k, $sm, [Drawing.Brushes]::Gray, $hx[$k], 250) }
        $rows = @(@("Teammate", "3", "1", "2", "0", "2100"), @("Ranger", "2", "0", "1", "0", "1234"), @("Friend", "0", "2", "3", "1", "800"))
        $y = 300
        foreach ($r in $rows) {
            $g.DrawString($r[0], $sm, $W, 300, $y)
            $g.DrawString($r[1], $sm, $W, 920, $y); $g.DrawString($r[2], $sm, $W, 1070, $y)
            $g.DrawString($r[3], $sm, $W, 1225, $y); $g.DrawString($r[4], $sm, $W, 1380, $y)
            $g.DrawString($r[5], $sm, $W, 1505, $y)
            $y += 50
        }
    }
})
$timer = New-Object Windows.Forms.Timer
$timer.Interval = 33
$timer.Add_Tick({ $form.Invalidate() })
$timer.Start()
[void]$form.ShowDialog()
