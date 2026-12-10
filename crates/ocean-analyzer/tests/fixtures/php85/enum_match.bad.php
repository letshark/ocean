<?php

declare(strict_types=1);

namespace Fixture\EnumMatchBad;

enum OrderError: string
{
    case NotFound = 'not_found';
    case OutOfStock = 'out_of_stock';
    case Cancelled = 'cancelled';
}

function status(OrderError $error): int
{
    return match ($error) { // expect: match-not-exhaustive
        OrderError::NotFound => 404,
        OrderError::OutOfStock => 409,
    };
}
