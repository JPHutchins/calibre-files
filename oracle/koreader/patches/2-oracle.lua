-- SPDX-License-Identifier: AGPL-3.0-or-later
-- SPDX-FileCopyrightText: 2026 JP Hutchins
--
-- Drives KOReader's calibre client headless for the calibre-files wire oracle.
-- ORACLE_CONNECTS: connection attempts before quitting.
-- ORACLE_SEARCH: newline-separated calibre search queries, run after the last attempt.
-- ORACLE_LIST_DELAY_S: how long KOReader is busy before it answers a request for its books.
-- ORACLE_LEAVES_AFTER_S: how long after the first attempt KOReader closes the connection itself.

local Event = require("ui/event")
local FFIUtil = require("ffi/util")
local InfoMessage = require("ui/widget/infomessage")
local UIManager = require("ui/uimanager")
local logger = require("logger")
local userpatch = require("userpatch")

local connects = tonumber(os.getenv("ORACLE_CONNECTS") or "1")
local searches = os.getenv("ORACLE_SEARCH") or ""
local list_delay = tonumber(os.getenv("ORACLE_LIST_DELAY_S") or "0")
local leaves_after = tonumber(os.getenv("ORACLE_LEAVES_AFTER_S") or "0")
local attempts = 0
local wireless_patched = false

local function connect()
    attempts = attempts + 1
    logger.info("oracle: connect attempt", attempts)
    UIManager:broadcastEvent(Event:new("StartWirelessConnection"))
    if attempts == 1 and leaves_after > 0 then
        UIManager:scheduleIn(leaves_after, function()
            UIManager:broadcastEvent(Event:new("CloseWirelessConnection"))
        end)
    end
end

local function search()
    local CalibreSearch = require("search")
    for _, option in ipairs(CalibreSearch.default_search_options) do
        CalibreSearch[option] = G_reader_settings:nilOrTrue("calibre_search_" .. option)
    end
    for _, option in ipairs(CalibreSearch.extra_search_options) do
        CalibreSearch[option] = G_reader_settings:isTrue("calibre_search_" .. option)
    end
    CalibreSearch.libraries = { [G_reader_settings:readSetting("inbox_dir")] = true }
    CalibreSearch:invalidateCache()
    local loaded, books = pcall(function() return CalibreSearch:getMetadata() end)
    CalibreSearch.books = loaded and books or {}
    logger.info("oracle: search books", loaded and #books or ("error " .. tostring(books)))
    for query in searches:gmatch("[^\n]+") do
        local ok, result = pcall(function() return CalibreSearch:findBooks(query) end)
        logger.info("oracle: search hits", query, ok and #result or ("error " .. tostring(result)))
    end
end

local function finish()
    if searches ~= "" then
        search()
    end
    logger.info("oracle: quitting after attempts", attempts)
    UIManager:quit(0)
end

local function attempt_ended()
    logger.info("oracle: attempt ended", attempts)
    UIManager:nextTick(attempts < connects and connect or finish)
end

local info_init = InfoMessage.init
InfoMessage.init = function(self, ...)
    logger.info("oracle: InfoMessage", self.text)
    if type(self.text) == "string" and self.text:find("Couldn't discover a calibre instance", 1, true) then
        attempt_ended()
    end
    return info_init(self, ...)
end

userpatch.registerPatchPluginFunc("calibre", function()
    if not wireless_patched then
        wireless_patched = true
        local CalibreWireless = require("wireless")
        local disconnect = CalibreWireless.disconnect
        CalibreWireless.disconnect = function(self, ...)
            local was_connected = self.calibre_socket ~= nil
            disconnect(self, ...)
            if was_connected then
                attempt_ended()
            end
        end
        if list_delay > 0 then
            local get_book_count = CalibreWireless.getBookCount
            CalibreWireless.getBookCount = function(self, ...)
                FFIUtil.sleep(list_delay)
                return get_book_count(self, ...)
            end
        end
    end
    if attempts == 0 then
        UIManager:nextTick(connect)
    end
end)
