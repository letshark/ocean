<?php

declare(strict_types=1);

// Run by SchedulerTest in a PHP process of its own, so the fork does not
// copy PHPUnit: starts the extension's runtime, forks, and has both
// processes sleep through the scheduler. The child's call returns
// AsyncError::Forked; the parent's runtime keeps working.
//
// Usage: php forked.php AUTOLOAD

use Ocean\Async\Async;
use Ocean\Async\AsyncError;
use Ocean\Async\Scheduler;
use Ocean\Result;

require $argv[1];

$outcome = static fn (Result $result): string => $result->match(
    ok: static fn (): string => 'ok',
    err: static fn (AsyncError $error): string => $error->name,
);

// The runtime starts on first use.
if ($outcome(Scheduler::run(static fn (): Result => Async::sleep(1))) !== 'ok') {
    fwrite(\STDERR, "the parent's first sleep failed\n");
    exit(1);
}

$pid = pcntl_fork();
if ($pid === -1) {
    fwrite(\STDERR, "fork failed\n");
    exit(1);
}
if ($pid === 0) {
    echo 'child: ', $outcome(Scheduler::run(static fn (): Result => Async::sleep(1))), "\n";
    exit(0);
}
pcntl_waitpid($pid, $status);
if (!pcntl_wifexited($status) || pcntl_wexitstatus($status) !== 0) {
    fwrite(\STDERR, "the child did not exit with 0\n");
    exit(1);
}
echo 'parent: ', $outcome(Scheduler::run(static fn (): Result => Async::sleep(1))), "\n";
