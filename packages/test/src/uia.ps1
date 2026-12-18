#Requires -Version 7.0

# Walks a process's UI Automation tree and prints it as JSON, one flat row per node with its depth.
# Read-only: no activation, focus or synthetic input.
#
# Attaching a UIA client is what activates AccessKit in the process, so the first walk of a fresh
# window can return an empty tree. Callers retry.

param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [int]$MaxDepth = 40,
  [int]$MaxNodes = 4000
)

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$root = [System.Windows.Automation.AutomationElement]::RootElement
$cond = New-Object System.Windows.Automation.PropertyCondition(
  [System.Windows.Automation.AutomationElement]::ProcessIdProperty, $ProcessId)
$windows = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $cond)

# Fetch the control view in one request per window. Live reads otherwise cross
# the process boundary for every property, pattern and tree edge.
$cache = [System.Windows.Automation.CacheRequest]::new()
$cache.TreeScope = [System.Windows.Automation.TreeScope]::Subtree
$cache.TreeFilter = [System.Windows.Automation.Automation]::ControlViewCondition
foreach ($item in @(
  [System.Windows.Automation.AutomationElement]::ControlTypeProperty
  [System.Windows.Automation.AutomationElement]::NameProperty
  [System.Windows.Automation.AutomationElement]::AutomationIdProperty
  [System.Windows.Automation.AutomationElement]::IsEnabledProperty
  [System.Windows.Automation.AutomationElement]::IsOffscreenProperty
  [System.Windows.Automation.AutomationElement]::BoundingRectangleProperty
  [System.Windows.Automation.AutomationElement]::LevelProperty
  [System.Windows.Automation.TogglePattern]::Pattern
  [System.Windows.Automation.TogglePattern]::ToggleStateProperty
  [System.Windows.Automation.SelectionItemPattern]::Pattern
  [System.Windows.Automation.SelectionItemPattern]::IsSelectedProperty
  [System.Windows.Automation.ExpandCollapsePattern]::Pattern
  [System.Windows.Automation.ExpandCollapsePattern]::ExpandCollapseStateProperty
  [System.Windows.Automation.ValuePattern]::Pattern
  [System.Windows.Automation.ValuePattern]::ValueProperty
  [System.Windows.Automation.ValuePattern]::IsReadOnlyProperty
  [System.Windows.Automation.RangeValuePattern]::Pattern
  [System.Windows.Automation.RangeValuePattern]::ValueProperty
  [System.Windows.Automation.RangeValuePattern]::MinimumProperty
  [System.Windows.Automation.RangeValuePattern]::MaximumProperty
)) {
  if ($null -ne $item) { $cache.Add($item) }
}
$out = New-Object System.Collections.Generic.List[object]
$count = 0

function Fin($v) {
  # An offscreen element reports an infinite rect; JSON has no infinity.
  if ([double]::IsInfinity($v) -or [double]::IsNaN($v)) { return -1 }
  return [int]$v
}

function Emit($el, $depth) {
  $script:count++
  $c = $el.Cached
  $row = [ordered]@{
    depth     = $depth
    type      = $c.ControlType.ProgrammaticName -replace '^ControlType\.', ''
    name      = $c.Name
    autoId    = $c.AutomationId
    enabled   = $c.IsEnabled
    offscreen = $c.IsOffscreen
    x = (Fin $c.BoundingRectangle.X)
    y = (Fin $c.BoundingRectangle.Y)
    w = (Fin $c.BoundingRectangle.Width)
    h = (Fin $c.BoundingRectangle.Height)
  }
  $p = $null
  if ($el.TryGetCachedPattern([System.Windows.Automation.TogglePattern]::Pattern, [ref]$p)) {
    $row.toggle = $p.Cached.ToggleState.ToString()
  }
  $p = $null
  if ($el.TryGetCachedPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) {
    $row.selected = $p.Cached.IsSelected
  }
  $p = $null
  if ($el.TryGetCachedPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$p)) {
    $row.expand = $p.Cached.ExpandCollapseState.ToString()
  }
  $p = $null
  if ($el.TryGetCachedPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$p)) {
    $row.value = $p.Cached.Value
    $row.readonly = $p.Cached.IsReadOnly
  }
  $p = $null
  if ($el.TryGetCachedPattern([System.Windows.Automation.RangeValuePattern]::Pattern, [ref]$p)) {
    $row.rangeValue = $p.Cached.Value
    $row.rangeMin = $p.Cached.Minimum
    $row.rangeMax = $p.Cached.Maximum
  }
  try {
    $lvl = $el.GetCachedPropertyValue([System.Windows.Automation.AutomationElement]::LevelProperty)
    if ($null -ne $lvl -and $lvl -ne 0) { $row.level = $lvl }
  } catch {}
  $script:out.Add([pscustomobject]$row)
}

function Walk($el, $depth) {
  if ($depth -gt $MaxDepth -or $script:count -ge $MaxNodes) { return }
  Emit $el $depth
  foreach ($child in $el.CachedChildren) {
    if ($script:count -ge $MaxNodes) { break }
    Walk $child ($depth + 1)
  }
}

foreach ($w in $windows) { Walk ($w.GetUpdatedCache($cache)) 0 }

# The array wrapper keeps a one-element result a JSON array rather than a bare
# object, and the `[array]` cast is what stops ConvertTo-Json binding the
# generic List to its -InputObject parameter by type.
$rows = [array]$out.ToArray()
ConvertTo-Json -InputObject $rows -Depth 4 -Compress
