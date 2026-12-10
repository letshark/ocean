<?php

declare(strict_types=1);

namespace Fixture\CloneWithBad;

final readonly class Point
{
    public function __construct(
        public int $x,
        public int $y,
    ) {}

    public function withText(): self
    {
        return clone($this, ['x' => 'five']); // gap: invalid-property-assignment-value (clone-with values are not checked against the property types)
    }

    public function withUnknown(): self
    {
        return clone($this, ['z' => 1]); // gap: non-existent-property (clone-with keys are not checked against the declared properties)
    }
}

function cloneNumber(int $number): int
{
    return clone($number); // expect: invalid-clone, never-return
}
