import re

xml_path = r'C:\Users\admin\Documents\poc1\algo_trading.xml'
with open(xml_path, encoding='utf-8') as f:
    content = f.read()

# Split by page
page_chunks = re.split(r'<page number="(\d+)"', content)
# page_chunks: [preamble, "1", page1_content, "2", page2_content, ...]

for i in range(1, min(len(page_chunks), 7), 2):
    page_num = page_chunks[i]
    chunk = page_chunks[i+1] if i+1 < len(page_chunks) else ""
    lefts = [float(m) for m in re.findall(r'left="([\d.]+)"', chunk)]
    
    if not lefts:
        continue
    
    # Build 10px bins
    bins = {}
    for l in lefts:
        b = int(l / 10) * 10
        bins[b] = bins.get(b, 0) + 1
    
    print(f'Page {page_num}: {len(lefts)} blocks')
    # Show bins in range 350-550 (the gap area)
    for k in range(300, 560, 10):
        count = bins.get(k, 0)
        bar = '#' * min(count, 40)
        print(f'  {k:4d}px: {count:3d} {bar}')
    print()
