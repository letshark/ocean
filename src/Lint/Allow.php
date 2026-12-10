<?php

declare(strict_types=1);

namespace Ocean\Lint;

/**
 * Allows one of Ocean's lints inside the function, method or class it is
 * on, with the reason it is right there:
 *
 *     #[Allow('blocking-call', reason: 'runs once at worker boot, before any request')]
 *     function warmUp(): void { ... }
 *
 * An allowance names one lint and covers the code it is attached to; a
 * closure inside an allowed method is a function of its own and needs its
 * own. `sea check` rejects an unknown lint name and a missing or empty
 * reason, through the constructor's types below. There is no other way to
 * silence a lint at one place: no comment pragma, no baseline (ADR-0002).
 */
#[\Attribute(\Attribute::TARGET_FUNCTION | \Attribute::TARGET_METHOD | \Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE)]
final readonly class Allow
{
    /**
     * @param 'unused-result'|'blocking-call'|'static-variable' $lint
     * @param non-empty-string $reason
     */
    public function __construct(
        public string $lint,
        public string $reason,
    ) {}
}
