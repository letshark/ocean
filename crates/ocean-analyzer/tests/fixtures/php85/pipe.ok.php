<?php

declare(strict_types=1);

namespace Fixture\Pipe;

function slug(string $title): string
{
    return $title
        |> trim(...)
        |> strtolower(...)
        |> (static fn(string $text): string => str_replace(' ', '-', $text));
}

function slugLength(string $title): int
{
    return slug($title) |> strlen(...);
}

echo slug(' Hello World '), ' ', slugLength(' Hello World '), "\n";
