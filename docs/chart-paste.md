# Paste onto a chart

Move the pointer over the chart you want to annotate. Press **Ctrl+V**. You can drag, select, resize or delete a drawing. **Ctrl+Z** reverses the last edit. When an editor, search box or table cell has focus, paste goes there.

| Clipboard content | What appears |
| --- | --- |
| Screenshot or copied bitmap | A movable image. A drop or **Image → Choose a picture** also accepts PNG and JPEG files. |
| Excel cells or tab-separated text | A table you can edit cell by cell. Display strings, including percentages, dates and currency, stay as text. |
| Ordinary text or an unrelated URL | An editable text drawing, up to 2,000 characters. URLs in a note are inert. |
| A public X or Twitter status URL | A foldable card with its post time and a marker when a matching candle is present. |
| Copied chart drawing | A copy using the chart's drawing placement rules. |

## Excel

Pasting a range creates an editable grid. **Properties → Text → Spreadsheet style** highlights a header row when text headings appear above amounts. It also right-aligns numbers in left-aligned cells. Turn it off for uniform alignment. The formatting affects only presentation, including for currencies and percentages.

Copy the range normally for editable values. Double-click a cell or select it and press Enter. Tab and the arrow keys move between cells. Paste a second range from the selected cell to fill several cells. A chart table holds 30 rows, 12 columns and 500 characters per cell. If a range does not fit, the table stays unchanged. The chart never runs a formula, macro or link.

For formatting such as merged cells, conditional colors or icons, choose **Home → Copy → Copy as Picture** in Excel, then paste. That creates an image. Other spreadsheet programs usually provide tab-separated cells. A single column copied as plain text can look like a note. Select the first cell of a chart table before pasting in that case.

Images are re-encoded locally. The longest side is limited to 2,000 pixels and saved image data to 600,000 bytes. Small screenshots use lossless PNG when possible. Large ones may be reduced or compressed. Cropping to the relevant area keeps small text readable. Image files are limited to 10 MiB, any input to 8,192 pixels per side and 32 megapixels.

## X posts

The card calculates the time from the [post ID](https://docs.x.com/fundamentals/x-ids) on this computer. It shows seconds and the chart's UTC offset. Old sequential IDs have no time. When a post falls in a market closure or beyond loaded history, the app cannot assign it to a candle. Check the chart session, change the interval or load more history.

- **Allow once** asks [X oEmbed](https://docs.x.com/x-for-websites/oembed-api) for this public preview. **Always allow** saves permission on this computer. **Cancel** keeps the time marker without a request. Restore prompts under **F1 → Privacy → Ask before loading X previews**.
- Public previews can be shortened, unavailable or removed. Use **Paste text** for your own full local copy of up to [25,000 characters](https://help.x.com/en/using-x/types-of-posts). A local copy is labelled separately. **View on X** opens your external browser.
- Use the chevron to collapse a card, then click the chip to open it. The mouse wheel over the expanded card reads its contents. The chart keeps its usual controls outside the card or over the collapsed chip.
- Check your chart before exporting a screenshot. Anything visible, including your local notes and pictures, may be included.
