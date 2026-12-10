<?php

declare(strict_types=1);

namespace Fixture\Php85Misc;

#[\Deprecated('use NEW_LIMIT', since: '1.1')]
const OLD_LIMIT = 10;

const NEW_LIMIT = 20;

class Base
{
    public function __construct(
        final public int $id, // false-positive: semantics (final on a promoted property is valid since PHP 8.5)
    ) {}

    public function name(): string
    {
        return 'base';
    }
}

final class Child extends Base
{
    #[\Override]
    public function name(): string
    {
        return 'child';
    }
}

/**
 * @param non-empty-list<int> $numbers
 */
function ends(array $numbers): string
{
    return array_first($numbers) . '-' . array_last($numbers);
}

echo ends([1, 2, 3]), ' ', new Child(7)->name(), ' ', NEW_LIMIT, "\n";
