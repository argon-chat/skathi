#Requires -Version 7.0

# Has a UI Automation client select or invoke one element of a process, found by name and control
# type. UI Automation asks the program itself: there is no pointer, no key and no activation.

param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][string]$Name,
  [Parameter(Mandatory=$true)][string]$Type,
  [Parameter(Mandatory=$true)][ValidateSet("invoke", "select")][string]$Action
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$element = [System.Windows.Automation.AutomationElement]
function Is($property, $value) { [System.Windows.Automation.PropertyCondition]::new($property, $value) }

$window = $element::RootElement.FindFirst("Children", (Is $element::ProcessIdProperty $ProcessId))
if ($null -eq $window) { throw "process $ProcessId has no window" }
$controlType = [System.Windows.Automation.ControlType]::$Type
$wanted = [System.Windows.Automation.AndCondition]::new(
  (Is $element::NameProperty $Name), (Is $element::ControlTypeProperty $controlType))
$found = $window.FindFirst("Descendants", $wanted)
if ($null -eq $found) { throw "there is no $Type named '$Name'" }
switch ($Action) {
  "invoke" { $found.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
  "select" { $found.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select() }
}
