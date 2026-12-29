--TEST--
Scheduler: a fork before first use is safe; after it, the child gets ExtensionException code 1, exits promptly, and the parent's runtime keeps working
--SKIPIF--
<?php if (!extension_loaded('pcntl')) die('skip needs pcntl'); ?>
--FILE--
<?php
declare(strict_types=1);

use Ocean\Ext\ExtensionException;

use function Ocean\Ext\cancel;
use function Ocean\Ext\timer;
use function Ocean\Ext\version;
use function Ocean\Ext\wait;

// run-tests.php sets USE_ZEND_ALLOC=0 under valgrind, which runs PHP many
// times slower; only the time limit depends on that.
$limitMs = getenv('USE_ZEND_ALLOC') === '0' ? 10_000 : 1_000;

/**
 * Forks; the child runs $child and exits with its result.
 *
 * @return array{int, float} the child's exit status and how long it took
 */
function forkAndWait(Closure $child): array
{
    $start = hrtime(true);
    $pid = pcntl_fork();
    if ($pid === 0) {
        exit($child());
    }
    pcntl_waitpid($pid, $status);

    return [pcntl_wifexited($status) ? pcntl_wexitstatus($status) : -1, (hrtime(true) - $start) / 1e6];
}

echo "a fork before first use starts its own runtime\n";
[$status, $ms] = forkAndWait(static function (): int {
    $ticket = timer(1);
    $results = [];
    for ($i = 0; $i < 20 && $results === []; $i++) {
        $results = wait(100);
    }

    return $results === [$ticket => null] ? 0 : 1;
});
var_dump($status, $ms < $limitMs);

echo "after first use, every call that touches the runtime fails in the child\n";
$running = timer(300);
[$status, $ms] = forkAndWait(static function () use ($running): int {
    $codes = [];
    $calls = [
        static fn () => timer(1),
        static fn () => wait(0),
        static fn () => cancel($running),
        // An invalid argument too: the guard comes first.
        static fn () => timer(-1),
    ];
    foreach ($calls as $call) {
        try {
            $call();
            $codes[] = 'none';
        } catch (ExtensionException $e) {
            $codes[] = $e->getCode();
            $message = $e->getMessage();
        }
    }
    echo 'child: ', implode(' ', $codes), "\n";
    echo 'child: ', preg_replace('/\d+/', 'N', $message), "\n";
    // version() touches nothing of the process.
    echo 'child: version ', version() === phpversion('ocean') ? 'works' : 'differs', "\n";

    // Exiting runs module shutdown, which must leave the parent's
    // runtime alone.
    return 0;
});
var_dump($status, $ms < $limitMs);

echo "the parent's runtime keeps working\n";
$results = [];
for ($i = 0; $i < 20 && $results === []; $i++) {
    $results = wait(100);
}
var_dump($results === [$running => null], wait(0));
?>
--EXPECT--
a fork before first use starts its own runtime
int(0)
bool(true)
after first use, every call that touches the runtime fails in the child
child: 1 1 1 1
child: the ocean extension's runtime belongs to process N and cannot be used in process N, which was forked from it
child: version works
int(0)
bool(true)
the parent's runtime keeps working
bool(true)
array(0) {
}
