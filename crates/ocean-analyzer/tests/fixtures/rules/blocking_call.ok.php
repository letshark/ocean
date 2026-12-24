<?php

declare(strict_types=1);

namespace Fixture\BlockingCall;

use Ocean\Lint\Allow;

/**
 * A function of this namespace that happens to be called sleep: calls to it
 * resolve here, not to PHP's sleep().
 */
function sleep(int $seconds): int
{
    return $seconds * 2;
}

function local(): string
{
    return (string) file_get_contents(__FILE__);
}

#[Allow('blocking-call', reason: 'runs once at worker start, before any request is served')]
function boot(): void
{
    usleep(1);
}

function main(): string
{
    boot();

    return sleep(2) . ' ' . (local() === '' ? 'empty' : 'read');
}
