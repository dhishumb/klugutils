// Excerpts of Jenkins's frontend (jenkinsci/jenkins 9ed3439f, src/main/js; MIT, see
// LICENSES.txt), as plain script on window.jenkinsUi: the tippy dropdowns
// (components/dropdowns/{templates,utils,hetero-list}.js), keyboard navigation
// (util/keyboard.js), dialog.js (components/dialogs/index.js) and the command palette
// (components/command-palette/index.js). The code is Jenkins's own wherever it decides
// how a popup opens, takes focus or closes; fetches, translations and icons are left
// out. Needs tippy.js 6.3.7 and @popperjs/core 2.11.8 (vendor/).
(function () {
  "use strict";

  function createElementFromHtml(html) {
    const template = document.createElement("template");
    template.innerHTML = html.trim();
    return template.content.firstElementChild;
  }

  // --- util/keyboard.js (verbatim)
  function makeKeyboardNavigable(
    container,
    itemsFunc,
    selectedClass,
    additionalBehaviours = () => {},
    hasKeyboardPriority = () =>
      window.getComputedStyle(container).visibility === "visible",
  ) {
    window.addEventListener("keyup", (e) => {
      let items = Array.from(itemsFunc());
      let selectedItem = items.find((a) => a.classList.contains(selectedClass));
      if (container && hasKeyboardPriority(container)) {
        if (e.key === "Tab") {
          if (items.includes(document.activeElement)) {
            if (selectedItem) {
              selectedItem.classList.remove(selectedClass);
            }
            selectedItem = document.activeElement;
            selectedItem.classList.add(selectedClass);
          }
        }
      }
    });
    window.addEventListener("keydown", (e) => {
      let items = Array.from(itemsFunc());
      let selectedItem = items.find((a) => a.classList.contains(selectedClass));
      if (container && hasKeyboardPriority(container)) {
        if (e.key === "ArrowDown") {
          e.preventDefault();
          if (selectedItem) {
            selectedItem.classList.remove(selectedClass);
            const next = items[items.indexOf(selectedItem) + 1];
            selectedItem = next ? next : items[0];
          } else {
            selectedItem = items[0];
          }
          scrollAndSelect(selectedItem, selectedClass, items);
        } else if (e.key === "ArrowUp") {
          e.preventDefault();
          if (selectedItem) {
            selectedItem.classList.remove(selectedClass);
            const previous = items[items.indexOf(selectedItem) - 1];
            selectedItem = previous ? previous : items[items.length - 1];
          } else {
            selectedItem = items[items.length - 1];
          }
          scrollAndSelect(selectedItem, selectedClass, items);
        } else if (e.key === "Enter") {
          if (selectedItem) {
            e.preventDefault();
            selectedItem.click();
          }
        } else {
          additionalBehaviours(selectedItem, e.key, e);
        }
      }
    });
  }

  function scrollAndSelect(selectedItem, selectedClass, items) {
    if (selectedItem) {
      selectedItem.scrollIntoView({ block: "nearest", behavior: "smooth" });
      selectedItem.classList.add(selectedClass);
      if (items.includes(document.activeElement)) {
        selectedItem.focus();
      }
    }
  }

  // --- components/dropdowns/templates.js
  const hideOnPopperBlur = {
    name: "hideOnPopperBlur",
    defaultValue: true,
    fn(instance) {
      return {
        onCreate() {
          instance.popper.addEventListener("focusout", (event) => {
            if (
              instance.props.hideOnPopperBlur &&
              event.relatedTarget &&
              !instance.popper.contains(event.relatedTarget)
            ) {
              instance.hide();
            }
          });
        },
      };
    },
  };

  function dropdown() {
    return {
      content: "<p class='jenkins-spinner'></p>",
      interactive: true,
      trigger: "click",
      allowHTML: true,
      placement: "bottom-start",
      arrow: false,
      theme: "dropdown",
      appendTo: document.body,
      plugins: [hideOnPopperBlur],
      offset: [0, 0],
      animation: "dropdown",
      duration: 250,
      onShow: (instance) => {
        if (
          instance.reference.classList.contains("hoverable-model-link") ||
          instance.reference.classList.contains("hoverable-children-model-link")
        ) {
          const dropdowns = document.querySelectorAll("[data-tippy-root]");
          Array.from(dropdowns).forEach((element) => {
            if (element && element._tippy) {
              element._tippy.hide();
            }
          });
        }
        const referenceParent = instance.reference.parentNode;
        if (referenceParent.classList.contains("model-link")) {
          referenceParent.classList.add("model-link--open");
        }
      },
    };
  }

  // menuItem: a GET item is a link, anything else a button (no icons, badges, POSTs).
  function menuItem(item, type = "jenkins-dropdown__item") {
    const tag = item.event && item.event.type === "GET" ? "a" : "button";
    const el = document.createElement(tag);
    el.className = type;
    if (tag === "a") {
      el.href = item.event.url;
    } else {
      el.type = "button";
    }
    el.textContent = item.displayName;
    if (item.onClick) {
      el.addEventListener("click", item.onClick);
    }
    return el;
  }

  // --- components/dropdowns/utils.js
  const SELECTED_ITEM_CLASS = "jenkins-dropdown__item--selected";

  function generateDropdown(element, callback, immediate, options = {}) {
    if (element._tippy && element._tippy.props.theme === "dropdown") {
      element._tippy.destroy();
    }
    tippy(
      element,
      Object.assign(
        {},
        dropdown(),
        {
          onCreate(instance) {
            const onload = () => {
              if (instance.loaded) {
                return;
              }
              document.addEventListener("click", (event) => {
                const isClickOnReference = instance.reference.contains(event.target);
                const isSelect = event.target.tagName === "SELECT";
                if (!isClickOnReference && !isSelect) {
                  instance.clickToHide = true;
                  instance.hide();
                }
              });
              callback(instance);
            };
            if (immediate) {
              onload();
            } else {
              ["mouseenter", "focus"].forEach((event) => {
                instance.reference.addEventListener(event, onload);
              });
            }
          },
          onHide(instance) {
            const referenceParent = instance.reference.parentNode;
            referenceParent.classList.remove("model-link--open");
            if (instance.props.trigger === "mouseenter" && !instance.clickToHide) {
              const dropdowns = document.querySelectorAll("[data-tippy-root]");
              const isMouseOverAnyDropdown = Array.from(dropdowns).some((dropdown) =>
                dropdown.matches(":hover"),
              );
              return !isMouseOverAnyDropdown;
            }
            instance.clickToHide = false;
            return true;
          },
        },
        options,
      ),
    );
  }

  function generateDropdownItems(items, compact = false) {
    const menuItems = document.createElement("div");
    menuItems.classList.add("jenkins-dropdown");
    if (compact === true) {
      menuItems.classList.add("jenkins-dropdown--compact");
    }
    items
      .map((item) => {
        if (item.type === "HEADER") {
          return createElementFromHtml(`<p class="jenkins-dropdown__heading">${item.displayName}</p>`);
        }
        if (item.type === "SEPARATOR") {
          return createElementFromHtml(`<div class="jenkins-dropdown__separator"></div>`);
        }
        if (item.type === "DISABLED") {
          return createElementFromHtml(`<p class="jenkins-dropdown__disabled">${item.displayName}</p>`);
        }
        return menuItem(item, "jenkins-dropdown__item");
      })
      .forEach((item) => menuItems.appendChild(item));

    makeKeyboardNavigable(
      menuItems,
      () => menuItems.querySelectorAll(".jenkins-dropdown__item"),
      SELECTED_ITEM_CLASS,
      (selectedItem, key, evt) => {
        if (!selectedItem) {
          return;
        }
        switch (key) {
          case "ArrowLeft": {
            const root = selectedItem.closest("[data-tippy-root]");
            if (root && root._tippy) {
              root._tippy.hide();
            }
            break;
          }
          default:
            if (selectedItem.onkeypress) {
              selectedItem.onkeypress(evt);
            }
        }
      },
      (container) => {
        const isVisible = window.getComputedStyle(container).visibility === "visible";
        const isLastDropdown = Array.from(document.querySelectorAll(".jenkins-dropdown"))
          .filter((dropdown) => container !== dropdown)
          .filter((dropdown) => window.getComputedStyle(dropdown).visibility === "visible")
          .every(
            (dropdown) =>
              !(container.compareDocumentPosition(dropdown) & Node.DOCUMENT_POSITION_FOLLOWING),
          );
        return isVisible && isLastDropdown;
      },
    );
    return menuItems;
  }

  // --- components/dropdowns/jumplists.js: the chevron Jenkins appends to every
  // A.model-link (a button; a span on Firefox), and its dropdown (items given, no fetch).
  function generateDropdownChevron(element) {
    const dropdownChevron = document.createElement("button");
    dropdownChevron.className = "jenkins-menu-dropdown-chevron";
    dropdownChevron.dataset.href = element.href;
    dropdownChevron.addEventListener("click", (event) => {
      event.preventDefault();
    });
    element.appendChild(dropdownChevron);
    return dropdownChevron;
  }

  function jumplist(element, items) {
    generateDropdown(element, (instance) => {
      instance.setContent(generateDropdownItems(items));
      instance.loaded = true;
    });
  }

  // `.dropdown-indicator` (a breadcrumb's chevron, a div with tabindex 0).
  function breadcrumb(element, items) {
    generateDropdown(
      element,
      (instance) => instance.setContent(generateDropdownItems(items)),
      false,
      { trigger: "click focus", offset: [-16, 10], animation: "tooltip", touch: false },
    );
  }

  // --- components/dropdowns/hetero-list.js: the "Add" button's dropdown.
  function createFilter(menu) {
    const filterInput = createElementFromHtml(
      `<input class="jenkins-input jenkins-search__input jenkins-dropdown__filter-input" placeholder="Filter" spellcheck="false" type="search"/>`,
    );
    filterInput.addEventListener("input", () => {
      const k = (filterInput.value || "").toLowerCase();
      for (const item of menu.querySelectorAll(".jenkins-dropdown__item")) {
        item.style.display = item.innerText.toLowerCase().includes(k) ? "inline-flex" : "none";
      }
    });
    filterInput.addEventListener("click", (event) => event.stopPropagation());
    filterInput.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
      }
    });
    const filterContainer = createElementFromHtml(`<div class="jenkins-dropdown__filter"></div>`);
    filterContainer.appendChild(filterInput);
    return filterContainer;
  }

  function heteroList(button, titles, insert) {
    tippy(
      button,
      Object.assign({}, dropdown(), {
        appendTo: undefined,
        onCreate(instance) {
          if (instance.loaded) {
            return;
          }
          instance.popper.addEventListener("click", () => {
            instance.hide();
          });
          instance.popper.addEventListener("keydown", (event) => {
            if (event.key === "Escape") {
              instance.hide();
            }
          });
        },
        onShow(instance) {
          const menuItems = titles.map((title) => ({
            displayName: title,
            onClick: (event) => {
              event.preventDefault();
              event.stopPropagation();
              insert(title);
            },
            type: "button",
          }));
          const menuContainer = document.createElement("div");
          const menu = generateDropdownItems(menuItems, true);
          menuContainer.appendChild(createFilter(menu));
          menuContainer.appendChild(menu);
          instance.setContent(menuContainer);
          button.dataset.expanded = "true";
        },
        onHide() {
          button.dataset.expanded = "false";
        },
      }),
    );
  }

  // --- components/dialogs/index.js
  const _defaults = {
    title: null,
    message: null,
    cancel: true,
    maxWidth: "475px",
    minWidth: "450px",
    type: "default",
    hideCloseButton: false,
    allowEmpty: false,
    submitButton: false,
    preventCloseOnOutsideClick: false,
    cancelText: "Cancel",
    okText: "OK",
  };

  function Dialog(dialogType, options) {
    this.dialogType = dialogType;
    this.options = Object.assign({}, _defaults, options);
    this.init();
  }

  Dialog.prototype.init = function () {
    this.dialog = document.createElement("dialog");
    this.dialog.classList.add("jenkins-dialog");
    this.dialog.style.maxWidth = this.options.maxWidth;
    this.dialog.style.minWidth = this.options.minWidth;
    document.body.appendChild(this.dialog);

    const title = createElementFromHtml(`<div class='jenkins-dialog__title'><span></span></div>`);
    this.dialog.appendChild(title);
    title.querySelector("span").innerText = this.options.title;

    const content = createElementFromHtml(`<div class='jenkins-dialog__contents'/>`);

    if (this.dialogType === "modal") {
      if (this.options.content != null) {
        content.appendChild(this.options.content);
      }
      if (this.options.hideCloseButton !== true) {
        const closeButton = createElementFromHtml(`
            <button class="jenkins-dialog__title__button jenkins-dialog__title__close-button jenkins-button">
              <span class="jenkins-visually-hidden">Close</span>
            </button>
          `);
        title.append(closeButton);
        closeButton.addEventListener("click", () =>
          this.dialog.dispatchEvent(new Event("cancel")),
        );
      }
      if (!this.options.preventCloseOnOutsideClick) {
        this.dialog.addEventListener("click", function (e) {
          if (e.target !== e.currentTarget) {
            return;
          }
          this.dispatchEvent(new Event("cancel"));
        });
      }
      this.ok = null;
      this.dialog.appendChild(content);
    } else {
      if (this.options.message != null && this.dialogType !== "prompt") {
        const messageContents = createElementFromHtml(
          `<div class="jenkins-form-item jenkins-!-text-color-secondary" style="line-height: 1.66" />`,
        );
        content.appendChild(messageContents);
        messageContents.innerText = this.options.message;
      }
      if (this.dialogType === "prompt") {
        let inputDiv = createElementFromHtml(`
            <div class="jenkins-form-item"><input data-id="input" type="text" class='jenkins-input'></div>`);
        content.appendChild(inputDiv);
        this.input = inputDiv.querySelector("[data-id=input]");
        if (this.options.message != null) {
          const message = createElementFromHtml(`<div class="jenkins-form-label" />`);
          inputDiv.insertBefore(message, this.input);
          message.innerText = this.options.message;
        }
      }
      this.dialog.appendChild(content);
      this.appendButtons();
      this.dialog.addEventListener("keydown", (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          if (this.ok.disabled == false) {
            this.ok.dispatchEvent(new Event("click"));
          }
        }
        if (e.key === "Escape") {
          e.preventDefault();
          this.dialog.dispatchEvent(new Event("cancel"));
        }
      });
    }
  };

  Dialog.prototype.appendButtons = function () {
    const buttons = createElementFromHtml(`
  <div id="bottom-sticker">
      <div class="bottom-sticker-inner jenkins-buttons-row">
        <button data-id="cancel" class="jenkins-button">${this.options.cancelText}</button>
        <button data-id="ok" type="button" class="jenkins-button jenkins-button--primary">${this.options.okText}</button>
      </div></div>`);
    this.dialog.querySelector(".jenkins-dialog__contents").appendChild(buttons);
    this.ok = buttons.querySelector("[data-id=ok]");
    this.cancel = buttons.querySelector("[data-id=cancel]");
    if (!this.options.cancel) {
      this.cancel.style.display = "none";
    } else {
      this.cancel.addEventListener("click", (e) => {
        e.preventDefault();
        this.dialog.dispatchEvent(new Event("cancel"));
      });
    }
    if (this.dialogType === "prompt" && !this.options.allowEmpty) {
      this.ok.disabled = true;
    }
  };

  Dialog.prototype.show = function () {
    return new Promise((resolve, cancel) => {
      this.dialog.showModal();
      this.dialog.addEventListener(
        "cancel",
        (e) => {
          e.preventDefault();
          history.pushState("", document.title, window.location.pathname + window.location.search);
          this.dialog.setAttribute("closing", "");
          this.dialog.addEventListener(
            "animationend",
            () => {
              this.dialog.removeAttribute("closing");
              this.dialog.remove();
            },
            { once: true },
          );
          cancel();
        },
        { once: true },
      );
      this.dialog.focus();
      if (this.input != null) {
        this.input.focus();
      }
      if (this.ok != null) {
        this.ok.addEventListener(
          "click",
          (e) => {
            e.preventDefault();
            resolve(this.dialogType === "prompt" ? this.input.value : true);
            this.dialog.dispatchEvent(new Event("cancel"));
          },
          { once: true },
        );
      }
    });
  };

  const dialog = {
    modal(content, options) {
      new Dialog("modal", Object.assign({ content }, options)).show().catch(() => {});
    },
    alert(title, options) {
      new Dialog("alert", Object.assign({ title, cancel: false }, options)).show().catch(() => {});
    },
    confirm(title, options) {
      return new Dialog("confirm", Object.assign({ title, okText: "Yes" }, options)).show();
    },
    prompt(title, options) {
      return new Dialog("prompt", Object.assign({ title }, options)).show();
    },
  };

  // --- components/command-palette/index.js: opened by the header's search button
  // (#root-action-SearchAction, also Ctrl/Cmd-K), a click on the wrapper outside the
  // palette closes it; Escape is the dialog's own (no Jenkins handler).
  function commandPalette() {
    const headerCommandPaletteButton = document.getElementById("root-action-SearchAction");
    const commandPalette = document.getElementById("command-palette");
    const commandPaletteWrapper = commandPalette.querySelector(".jenkins-command-palette__wrapper");
    const commandPaletteInput = document.getElementById("command-bar");
    const searchResults = document.getElementById("search-results");
    const searchResultsContainer = document.getElementById("search-results-container");
    makeKeyboardNavigable(
      searchResultsContainer,
      () => searchResults.querySelectorAll("a"),
      "jenkins-command-palette__results__item--hover",
      () => {},
      () => commandPalette.open,
    );
    headerCommandPaletteButton.addEventListener("click", function () {
      if (commandPalette.hasAttribute("open")) {
        hideCommandPalette();
      } else {
        showCommandPalette();
      }
    });
    commandPaletteWrapper.addEventListener("click", function (e) {
      if (e.target !== e.currentTarget) {
        return;
      }
      hideCommandPalette();
    });
    function showCommandPalette() {
      commandPalette.showModal();
      commandPaletteInput.focus();
      commandPaletteInput.setSelectionRange(0, commandPaletteInput.value.length);
    }
    function hideCommandPalette() {
      commandPalette.setAttribute("closing", "");
      commandPalette.addEventListener(
        "animationend",
        () => {
          commandPalette.removeAttribute("closing");
          commandPalette.close();
        },
        { once: true },
      );
    }
  }

  window.jenkinsUi = {
    makeKeyboardNavigable,
    generateDropdown,
    generateDropdownItems,
    generateDropdownChevron,
    jumplist,
    breadcrumb,
    heteroList,
    dialog,
    commandPalette,
  };
})();
