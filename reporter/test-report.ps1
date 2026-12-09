param(
  [Parameter(Mandatory = $true)]
  [string]$Endpoint
)

$report = @{
  kind = "bug"
  title = "Test report from PowerShell"
  description = "Testing the OneLauncher issue proxy endpoint."
  diagnostics = "No sensitive diagnostics."
  platform = "windows"
  appVersion = "local-test"
  osVersion = [System.Environment]::OSVersion.VersionString
  installationId = "7f3a9b21-8c4d-4e12-9a21-123456789abc"
} | ConvertTo-Json -Depth 5

Write-Host "Submitting first report..."
$first = Invoke-RestMethod -Method Post -Uri "$Endpoint/report" `
  -ContentType "application/json" -Body $report
$first | ConvertTo-Json -Depth 8

Write-Host "`nSubmitting identical report from same installation..."
$second = Invoke-RestMethod -Method Post -Uri "$Endpoint/report" `
  -ContentType "application/json" -Body $report
$second | ConvertTo-Json -Depth 8
