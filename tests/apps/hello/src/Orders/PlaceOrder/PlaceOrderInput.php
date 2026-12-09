<?php

declare(strict_types=1);

namespace Ocean\TestApps\Hello\Orders\PlaceOrder;

use Ocean\Result;

/**
 * The input of the endpoint, read from a JSON body. Architecture section 7
 * moves this validation into the runtime later; the Action keeps the same
 * shape either way.
 */
final readonly class PlaceOrderInput
{
    private function __construct(
        public int $quantity,
    ) {}

    /**
     * @return Result<self, PlaceOrderError>
     */
    public static function fromJson(string $body): Result
    {
        try {
            $data = json_decode($body, true, 512, \JSON_THROW_ON_ERROR);
        } catch (\JsonException) {
            return Result::err(PlaceOrderError::NotJson);
        }
        if (!\is_array($data) || !\is_int($data['quantity'] ?? null)) {
            return Result::err(PlaceOrderError::MissingQuantity);
        }

        return Result::ok(new self($data['quantity']));
    }
}
