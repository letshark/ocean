--TEST--
Scheduler: tickets count up from 1, wait() reports results in order of completion, and returns at once when nothing runs
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

/**
 * Waits until $count results have arrived.
 *
 * @return array<int, mixed> the results, in the order they arrived
 */
function collect(int $count): array
{
    $results = [];
    while (count($results) < $count) {
        $results += wait(100);
    }

    return $results;
}

echo "nothing started: wait() returns at once\n";
$start = hrtime(true);
var_dump(wait(100), (hrtime(true) - $start) / 1e6 < 50);

echo "three timers finish in order of their length, not of their start\n";
$slow = timer(60);
$fast = timer(10);
$middle = timer(30);
var_dump([$slow, $fast, $middle] === [1, 2, 3]);
$results = collect(3);
var_dump(array_keys($results) === [$fast, $middle, $slow], array_values(array_unique($results)));

echo "collected results are not reported again; nothing runs, so wait() returns at once\n";
$start = hrtime(true);
var_dump(wait(100), (hrtime(true) - $start) / 1e6 < 50);

echo "a timer of 0 ms finishes too\n";
$zero = timer(0);
var_dump($zero, collect(1) === [$zero => null]);
?>
--EXPECT--
nothing started: wait() returns at once
array(0) {
}
bool(true)
three timers finish in order of their length, not of their start
bool(true)
bool(true)
array(1) {
  [0]=>
  NULL
}
collected results are not reported again; nothing runs, so wait() returns at once
array(0) {
}
bool(true)
a timer of 0 ms finishes too
int(4)
bool(true)
