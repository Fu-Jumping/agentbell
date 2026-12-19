param(
    [Parameter(Mandatory = $true)][string]$Action,
    [string]$TargetId = "",
    [int]$Minutes = -1
)

$ErrorActionPreference = 'Stop'
$user = $env:USERNAME
$sha = [System.Security.Cryptography.SHA256]::Create()
$hash = ([System.BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($user))) -replace '-', '').Substring(0, 8).ToLower()
$name = 'agentbell.v1.' + $hash

$payload = [ordered]@{
    v = 1
    kind = 'command'
    id = 'ps-' + [System.Guid]::NewGuid().ToString('N').Substring(0, 8)
    action = $Action
}
if ($TargetId -ne '') { $payload.target_id = $TargetId }
if ($Minutes -ge 0) { $payload.minutes = $Minutes }

$pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $name, [System.IO.Pipes.PipeDirection]::InOut)
$reader = $null
try {
    $pipe.Connect(1500)
    $line = ($payload | ConvertTo-Json -Compress) + "`n"
    $bytes = [System.Text.Encoding]::UTF8.GetBytes($line)
    $pipe.Write($bytes, 0, $bytes.Length)
    $pipe.Flush()
    $reader = New-Object System.IO.StreamReader($pipe)
    $reader.ReadLine()
} finally {
    if ($reader) { $reader.Dispose() }
    if ($pipe) { $pipe.Dispose() }
    if ($sha) { $sha.Dispose() }
}
