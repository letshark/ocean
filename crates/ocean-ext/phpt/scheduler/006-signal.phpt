--TEST--
Scheduler: a SIGTERM handler runs within about 100 ms while the PHP thread waits in Rust
--SKIPIF--
<?php if (!extension_loaded('pcntl')) die('skip needs pcntl'); ?>
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

// run-tests.php sets USE_ZEND_ALLOC=0 under valgrind, which runs PHP many
// times slower; only the time limit depends on that.
$limitMs = getenv('USE_ZEND_ALLOC') === '0' ? 2_000 : 550;

pcntl_async_signals(true);
$start = hrtime(true);
$handledAtMs = null;
pcntl_signal(SIGTERM, static function () use (&$handledAtMs, $start): void {
    $handledAtMs = (hrtime(true) - $start) / 1e6;
});

// Another process sends SIGTERM about 300 ms from now, while this one
// waits in Rust for a 1 s timer. The signal does not end the wait; PHP
// runs the handler once wait() returns, which is within 100 ms.
$killer = proc_open(['sh', '-c', 'sleep 0.3; kill -TERM ' . getmypid()], [], $pipes);
$ticket = timer(1_000);
$results = [];
while ($results === []) {
    $results = wait(5_000);
}
proc_close($killer);

var_dump($results === [$ticket => null]);
var_dump($handledAtMs !== null && $handledAtMs >= 250 && $handledAtMs < $limitMs);
if (!($handledAtMs !== null && $handledAtMs < $limitMs)) {
    echo 'handler ran at ', var_export($handledAtMs, true), " ms\n";
}
?>
--EXPECT--
bool(true)
bool(true)
