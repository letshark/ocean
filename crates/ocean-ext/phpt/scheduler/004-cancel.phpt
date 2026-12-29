--TEST--
Scheduler: cancel() drops a running operation before it returns, and its result is never reported
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\cancel;
use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

$start = hrtime(true);

echo "ten running timers, cancelled: all dropped when cancel() returns\n";
$tickets = [];
for ($i = 0; $i < 10; $i++) {
    $tickets[] = timer(5_000);
}
var_dump(ocean_probe_live_operations());
var_dump(array_unique(array_map(cancel(...), $tickets)));
var_dump(ocean_probe_live_operations());

echo "a second cancel finds nothing; so do tickets never handed out\n";
var_dump(cancel($tickets[0]), cancel(0), cancel(-1), cancel(PHP_INT_MAX));

echo "a timer already due but not run yet: cancelled, never reported\n";
$due = timer(1);
usleep(20_000);
var_dump(cancel($due), ocean_probe_live_operations(), wait(50));

echo "cancelling one leaves the others running\n";
$kept = timer(10);
$cancelled = timer(10);
var_dump(cancel($cancelled), ocean_probe_live_operations());
$results = [];
while (count($results) < 1 && (hrtime(true) - $start) / 1e6 < 5_000) {
    $results += wait(100);
}
var_dump($results === [$kept => null], ocean_probe_live_operations(), wait(50));

echo "nothing waited for a 5 s timer\n";
var_dump((hrtime(true) - $start) / 1e6 < 2_000);
?>
--EXPECT--
ten running timers, cancelled: all dropped when cancel() returns
int(10)
array(1) {
  [0]=>
  bool(true)
}
int(0)
a second cancel finds nothing; so do tickets never handed out
bool(false)
bool(false)
bool(false)
bool(false)
a timer already due but not run yet: cancelled, never reported
bool(true)
int(0)
array(0) {
}
cancelling one leaves the others running
bool(true)
int(1)
bool(true)
int(0)
array(0) {
}
nothing waited for a 5 s timer
bool(true)
