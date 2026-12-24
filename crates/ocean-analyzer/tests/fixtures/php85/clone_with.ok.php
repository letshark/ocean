<?php

declare(strict_types=1);

namespace Fixture\CloneWith;

final readonly class Point
{
    public function __construct(
        public int $x,
        public int $y,
    ) {}

    public function withX(int $x): self
    {
        return clone($this, ['x' => $x]);
    }

    public function copy(): self
    {
        return clone ($this);
    }
}

$point = new Point(1, 2)->withX(5);
$copy = clone $point;
echo $point->x, ',', $point->y, ' ', $copy->copy()->x, "\n";
