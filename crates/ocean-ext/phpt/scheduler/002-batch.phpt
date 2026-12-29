--TEST--
Scheduler: one wait() reports every operation that finished, not one at a time
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

// run-tests.php sets USE_ZEND_ALLOC=0 under valgrind, which runs PHP many
// times slower: a wait() of 100 ms may then end before the runtime has
// run every due timer, so the results come in a few more batches.
$maxWaits = getenv('USE_ZEND_ALLOC') === '0' ? 20 : 3;

// 100 timers of 20 ms. Operations progress only inside wait(), so after
// 50 ms of usleep() all of them are due, and they fire together.
$tickets = [];
for ($i = 0; $i < 100; $i++) {
    $tickets[] = timer(20);
}
usleep(50_000);

$batches = [];
$results = [];
while (count($results) < 100 && count($batches) < 100) {
    $batch = wait(100);
    $batches[] = count($batch);
    $results += $batch;
}
echo 'largest batch: ', max($batches) > 1 ? 'more than one' : max($batches), "\n";
echo 'waits: ', count($batches) <= $maxWaits ? 'few' : implode(' ', $batches), "\n";
sort($tickets);
$collected = array_keys($results);
sort($collected);
var_dump($collected === $tickets);
?>
--EXPECT--
largest batch: more than one
waits: few
bool(true)
