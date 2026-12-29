--TEST--
Scheduler: wait() returns an empty batch after its timeout, and never waits more than 100 ms
--FILE--
<?php
declare(strict_types=1);

use function Ocean\Ext\cancel;
use function Ocean\Ext\timer;
use function Ocean\Ext\wait;

// run-tests.php sets USE_ZEND_ALLOC=0 under valgrind, which runs PHP many
// times slower; only the upper limits depend on that.
$slack = getenv('USE_ZEND_ALLOC') === '0' ? 1000 : 100;

/** Milliseconds one wait($milliseconds) takes. */
function timed(int $milliseconds): float
{
    $start = hrtime(true);
    $batch = wait($milliseconds);
    $elapsed = (hrtime(true) - $start) / 1e6;
    if ($batch !== []) {
        echo 'unexpected results: ', json_encode($batch), "\n";
    }

    return $elapsed;
}

$long = timer(10_000);

$elapsed = timed(20);
echo 'wait(20): ', $elapsed >= 19 && $elapsed < 20 + $slack ? 'about 20 ms' : "{$elapsed} ms", "\n";

foreach ([101, 5_000, PHP_INT_MAX] as $milliseconds) {
    $elapsed = timed($milliseconds);
    echo "wait({$milliseconds}): ", $elapsed >= 99 && $elapsed < 100 + $slack ? 'about 100 ms' : "{$elapsed} ms", "\n";
}

$elapsed = timed(0);
echo 'wait(0): ', $elapsed < $slack ? 'at once' : "{$elapsed} ms", "\n";

var_dump(cancel($long));
?>
--EXPECT--
wait(20): about 20 ms
wait(101): about 100 ms
wait(5000): about 100 ms
wait(9223372036854775807): about 100 ms
wait(0): at once
bool(true)
