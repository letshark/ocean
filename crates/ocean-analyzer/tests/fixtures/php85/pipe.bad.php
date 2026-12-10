<?php

declare(strict_types=1);

namespace Fixture\PipeBad;

function half(int $number): int
{
    return intdiv($number, 2);
}

function lengthAsString(string $title): string
{
    return $title |> strlen(...); // expect: invalid-return-statement
}

function halfOfTitle(string $title): int
{
    return $title |> half(...); // expect: invalid-argument
}
