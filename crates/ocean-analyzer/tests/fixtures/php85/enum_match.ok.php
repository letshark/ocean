<?php

declare(strict_types=1);

namespace Fixture\EnumMatch;

enum OrderError: string
{
    case NotFound = 'not_found';
    case OutOfStock = 'out_of_stock';
}

function status(OrderError $error): int
{
    return match ($error) {
        OrderError::NotFound => 404,
        OrderError::OutOfStock => 409,
    };
}

echo status(OrderError::from('out_of_stock')), "\n";
