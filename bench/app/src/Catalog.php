<?php

declare(strict_types=1);

namespace App;

/**
 * A worker-scoped service, as a domain service would be: the container
 * builds it once per worker and hands it to the Action.
 */
final readonly class Catalog
{
    /**
     * About 1 KB once encoded, built on every call, as every comparison
     * stack builds it on every request.
     *
     * @return list<array{id: int, name: string, price: float, tags: list<string>, in_stock: bool}>
     */
    public function items(): array
    {
        $items = [];
        for ($id = 1; $id <= 12; $id++) {
            $items[] = [
                'id' => $id,
                'name' => sprintf('Item %02d', $id),
                'price' => $id + 0.5,
                'tags' => ['red', 'blue'],
                'in_stock' => $id % 3 !== 0,
            ];
        }

        return $items;
    }
}
