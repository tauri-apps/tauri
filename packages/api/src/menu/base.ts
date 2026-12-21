// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import { Channel, invoke, Resource } from '../core'
import { transformImage } from '../image'
import { CheckMenuItemOptions } from './checkMenuItem'
import { IconMenuItemOptions } from './iconMenuItem'
import { MenuOptions } from './menu'
import { MenuItemOptions } from './menuItem'
import { PredefinedMenuItemOptions } from './predefinedMenuItem'
import { SubmenuOptions } from './submenu'

/**
 * The kind of a menu item, used internally to route IPC calls to the right
 * Rust-side type.
 *
 * @ignore
 */
export type ItemKind =
  | 'MenuItem'
  | 'Predefined'
  | 'Check'
  | 'Icon'
  | 'Submenu'
  | 'Menu'

type MenuItemOptionsAlias =
  | MenuItemOptions
  | SubmenuOptions
  | IconMenuItemOptions
  | PredefinedMenuItemOptions
  | CheckMenuItemOptions

function injectChannel(i: MenuItemOptionsAlias): MenuItemOptionsAlias & {
  handler?: Channel<string>
} {
  if ('items' in i) {
    return {
      ...i,
      items: i.items?.map((item) =>
        'rid' in item ? item : injectChannel(item)
      )
    }
  } else if ('action' in i && i.action) {
    const handler = new Channel<string>()
    handler.onmessage = i.action
    const { action: _action, ...rest } = i
    return { ...rest, handler }
  }
  return { ...i }
}

/**
 * Transforms menu items from various types into a type acceptable by Rust.
 *
 * @ignore
 */
export function prepareItem(
  i: { rid: number; kind: string } | MenuItemOptionsAlias
): [number, string] | MenuItemOptionsAlias {
  if ('rid' in i) {
    return [i.rid, i.kind]
  }

  let prepared = i

  if (
    'item' in prepared
    && typeof prepared.item === 'object'
    && prepared.item.About?.icon
  ) {
    prepared = {
      ...prepared,
      item: {
        ...prepared.item,
        About: {
          ...prepared.item.About,
          icon: transformImage(prepared.item.About.icon)
        }
      }
    }
  }

  if ('icon' in prepared && prepared.icon) {
    prepared = { ...prepared, icon: transformImage(prepared.icon) }
  }

  if ('items' in prepared && prepared.items) {
    prepared = {
      ...prepared,
      // @ts-expect-error the `prepareItem` return doesn't exactly match
      // this is fine, because the difference is in `[number, string]` variant
      items: prepared.items.map(prepareItem)
    }
  }

  return injectChannel(prepared)
}

/**
 * Creates a menu or menu item on the Rust side. Implementation detail of the
 * `new` static methods of the menu classes.
 *
 * @ignore
 */
export async function newMenu(
  kind: ItemKind,
  opts?:
    | MenuOptions
    | MenuItemOptions
    | SubmenuOptions
    | PredefinedMenuItemOptions
    | CheckMenuItemOptions
    | IconMenuItemOptions
): Promise<[number, string]> {
  const handler = new Channel<string>()
  let options = opts

  if (opts && typeof opts === 'object') {
    options = { ...opts }
    if ('action' in options && options.action) {
      handler.onmessage = options.action
      delete options.action
    }

    // about predefined menu item icon
    if (
      'item' in options
      && options.item
      && typeof options.item === 'object'
      && 'About' in options.item
      && options.item.About
      && typeof options.item.About === 'object'
      && 'icon' in options.item.About
      && options.item.About.icon
    ) {
      options = {
        ...options,
        item: {
          ...options.item,
          About: {
            ...options.item.About,
            icon: transformImage(options.item.About.icon)
          }
        }
      }
    }

    // icon menu item icon
    if ('icon' in options && options.icon) {
      options = { ...options, icon: transformImage(options.icon) }
    }

    // submenu items
    if ('items' in options && options.items) {
      options = {
        ...options,
        // @ts-expect-error the `prepareItem` return doesn't exactly match
        // this is fine, because the difference is in `[number, string]` variant
        items: options.items.map(prepareItem)
      }
    }
  }

  return invoke('plugin:menu|new', {
    kind,
    options,
    handler
  })
}

/**
 * The base class of every menu and menu item type.
 *
 * It is not constructible on its own: create a {@linkcode Menu}, {@linkcode Submenu},
 * {@linkcode MenuItem}, {@linkcode CheckMenuItem}, {@linkcode IconMenuItem} or
 * {@linkcode PredefinedMenuItem} instead. It provides the `id` shared by all of
 * them and, through {@linkcode Resource}, the `rid` and `close()` used to release
 * the Rust-side object.
 */
export class MenuItemBase extends Resource {
  /** @ignore */
  readonly #id: string
  /** @ignore */
  readonly #kind: ItemKind

  /** The id of this item. */
  get id(): string {
    return this.#id
  }

  /** @ignore */
  get kind(): string {
    return this.#kind
  }

  /** @ignore */
  protected constructor(rid: number, id: string, kind: ItemKind) {
    super(rid)
    this.#id = id
    this.#kind = kind
  }
}
