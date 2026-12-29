--TEST--
Scheduler: with timers running, a worker exits in under 1 s, on exit and on SIGTERM with a handler
--SKIPIF--
<?php if (!extension_loaded('pcntl')) die('skip needs pcntl'); ?>
--FILE--
<?php
declare(strict_types=1);

/**
 * Runs $code in a new PHP process, which loads the extension the same
 * way as this one. Once it prints "ready", optionally sends it $signal,
 * then waits for it to end.
 *
 * @return array{float, string} ms from "ready" to the end, and how it ended
 */
function child(string $code, ?int $signal = null): array
{
    $process = proc_open(
        [PHP_BINARY, '-r', 'use function Ocean\Ext\timer; use function Ocean\Ext\wait;' . $code],
        [1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
        $pipes,
    );
    $ready = fgets($pipes[1]);
    $start = hrtime(true);
    if ($signal !== null) {
        proc_terminate($process, $signal);
    }
    while (($status = proc_get_status($process))['running']) {
        usleep(1_000);
    }
    $elapsedMs = (hrtime(true) - $start) / 1e6;
    $stderr = stream_get_contents($pipes[2]);
    proc_close($process);
    $how = $status['signaled'] ? "signal {$status['termsig']}" : "exit {$status['exitcode']}";
    if ($ready !== "ready\n" || $stderr !== '') {
        $how .= ' (ready: ' . var_export($ready, true) . ', stderr: ' . var_export($stderr, true) . ')';
    }

    return [$elapsedMs, $how];
}

$timers = 'for ($i = 0; $i < 10; $i++) { timer(5_000); }';
$cases = [
    'exit with 10 timers of 5 s running' => [$timers . 'wait(0); echo "ready\n";', null],
    'SIGTERM while waiting, the handler calls exit(0)' => [
        'pcntl_async_signals(true); pcntl_signal(SIGTERM, static fn () => exit(0));'
            . $timers . 'echo "ready\n"; while (true) { wait(100); }',
        SIGTERM,
    ],
];
foreach ($cases as $label => [$code, $signal]) {
    [$elapsedMs, $how] = child($code, $signal);
    printf("%s: %s, %s\n", $label, $how, $elapsedMs < 1_000 ? 'under 1 s' : "took {$elapsedMs} ms");
}
?>
--EXPECT--
exit with 10 timers of 5 s running: exit 0, under 1 s
SIGTERM while waiting, the handler calls exit(0): exit 0, under 1 s
