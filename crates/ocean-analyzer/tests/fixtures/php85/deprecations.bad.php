<?php

declare(strict_types=1);

namespace Fixture\DeprecationsBad;

function toInt(string $value): int
{
    return (integer) $value; // expect: deprecated-cast
}

function label(int $code): string
{
    switch ($code) {
        case 1; // expect: deprecated-feature, deprecated-switch-semicolon
            return 'one';
        default:
            return 'other';
    }
}

function today(): string
{
    return `date`; // expect: deprecated-shell-execute-string, no-shell-execute-string, blocking-call
}
