<?php

declare(strict_types=1);

/**
 * The `ocean` extension's surface as lines of text, one per function,
 * class, constant, property and method, sorted: what the extension
 * registers and what stubs/ocean.php declares are compared through it
 * (ext/002-stubs.phpt). The conformance probes (`Ocean\Ext\Probe\`,
 * `ocean_probe_*`) are left out: only test builds have them, and the
 * stubs do not declare them. Defaults are compared as "optional", not by
 * value.
 *
 * @param list<ReflectionFunction> $functions
 * @param list<ReflectionClass<object>> $classes
 *
 * @return list<string>
 */
function ocean_surface(array $functions, array $classes): array
{
    $lines = [];
    foreach ($functions as $function) {
        $name = $function->getName();
        if (str_starts_with($name, 'ocean_probe_') || str_starts_with($name, 'Ocean\\Ext\\Probe\\')) {
            continue;
        }
        $lines[] = 'function ' . $name . ocean_surface_signature($function);
    }
    foreach ($classes as $class) {
        $name = $class->getName();
        if (str_starts_with($name, 'Ocean\\Ext\\Probe\\')) {
            continue;
        }
        $kind = match (true) {
            $class->isInterface() => 'interface',
            $class->isEnum() => 'enum',
            $class->isTrait() => 'trait',
            default => 'class',
        };
        $flags = array_keys(array_filter([
            'final' => $class->isFinal() && $kind === 'class',
            'abstract' => $class->isAbstract() && $kind === 'class',
            'readonly' => $class->isReadOnly(),
        ]));
        $line = implode(' ', [...$flags, $kind, $name]);
        $parent = $class->getParentClass();
        if ($parent !== false) {
            $line .= ' extends ' . $parent->getName();
        }
        $interfaces = $class->getInterfaceNames();
        sort($interfaces);
        if ($interfaces !== []) {
            $line .= ' implements ' . implode(', ', $interfaces);
        }
        $lines[] = $line;
        foreach ($class->getReflectionConstants() as $constant) {
            if ($constant->getDeclaringClass()->getName() === $name) {
                $lines[] = "const {$name}::{$constant->getName()}";
            }
        }
        foreach ($class->getProperties() as $property) {
            if ($property->getDeclaringClass()->getName() === $name) {
                $lines[] = sprintf(
                    'property %s::$%s %s%s%s',
                    $name,
                    $property->getName(),
                    ocean_surface_visibility($property),
                    $property->isStatic() ? ' static' : '',
                    $property->hasType() ? ' ' . $property->getType() : '',
                );
            }
        }
        foreach ($class->getMethods() as $method) {
            if ($method->getDeclaringClass()->getName() === $name) {
                $lines[] = sprintf(
                    'method %s::%s%s %s%s%s%s',
                    $name,
                    $method->getName(),
                    ocean_surface_signature($method),
                    ocean_surface_visibility($method),
                    $method->isStatic() ? ' static' : '',
                    $method->isFinal() ? ' final' : '',
                    $method->isAbstract() ? ' abstract' : '',
                );
            }
        }
    }
    sort($lines);

    return $lines;
}

function ocean_surface_signature(ReflectionFunctionAbstract $function): string
{
    $parameters = [];
    foreach ($function->getParameters() as $parameter) {
        $parameters[] = trim(sprintf(
            '%s %s%s$%s%s',
            $parameter->hasType() ? (string) $parameter->getType() : '',
            $parameter->isPassedByReference() ? '&' : '',
            $parameter->isVariadic() ? '...' : '',
            $parameter->getName(),
            $parameter->isOptional() && !$parameter->isVariadic() ? ' optional' : '',
        ));
    }
    $return = $function->hasReturnType() ? ': ' . $function->getReturnType() : '';

    return '(' . implode(', ', $parameters) . ')' . $return;
}

function ocean_surface_visibility(ReflectionProperty|ReflectionMethod $member): string
{
    return match (true) {
        $member->isPrivate() => 'private',
        $member->isProtected() => 'protected',
        default => 'public',
    };
}
