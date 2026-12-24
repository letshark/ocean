<?php

declare(strict_types=1);

namespace Ocean\Lint;

/**
 * Allows one of Ocean's lints where it is right, with the reason:
 *
 *     #[Allow('blocking-call', reason: 'runs once at worker boot, before any request')]
 *     function warmUp(): void { ... }
 *
 * What it covers:
 * - on a function, method, closure or arrow function: its own body;
 * - on a class, enum or trait: the bodies of its methods, not closures
 *   inside them. A closure is a function of its own and needs its own
 *   allowance, wherever it is.
 * An allowance names one lint; repeat the attribute for another.
 *
 * The lint is written as a string literal: a constant is not read, and
 * `sea check` refuses it (`invalid-allow`). An unknown lint name, or a
 * missing or empty reason, is refused through the constructor's types
 * below. An allowance refused for any of these allows nothing.
 *
 * There is no other way to silence one of Ocean's lints at one place: no
 * comment pragma, no baseline (ADR-0002). `global` and `$GLOBALS` are
 * Mago's own lint (`no-global`), set by its level, not by this attribute.
 * Code outside any function is not checked for `static-state`: an
 * application's files are loaded once per worker.
 */
#[\Attribute(\Attribute::TARGET_FUNCTION | \Attribute::TARGET_METHOD | \Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE)]
final readonly class Allow
{
    /**
     * @param 'unused-result'|'blocking-call'|'static-state' $lint
     * @param non-empty-string $reason
     */
    public function __construct(
        public string $lint,
        public string $reason,
    ) {}
}
