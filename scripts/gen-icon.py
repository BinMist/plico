"""生成 Plico 应用图标（1024×1024）。

图形语义：三条由宽到窄的白色横条，表示“层层收拢”。
配色走石墨渐变，避免和系统默认蓝撞车，也方便以后做单色变体。
"""
from PIL import Image, ImageDraw

SIZE = 1024
RADIUS = 230


def squircle_mask():
    mask = Image.new("L", (SIZE, SIZE), 0)
    draw = ImageDraw.Draw(mask)
    draw.rounded_rectangle((0, 0, SIZE - 1, SIZE - 1), radius=RADIUS, fill=255)
    return mask


def gradient():
    gradient_img = Image.new("RGB", (SIZE, SIZE))
    draw = ImageDraw.Draw(gradient_img)
    top = (58, 62, 70)
    bottom = (24, 26, 30)
    for y in range(SIZE):
        t = y / (SIZE - 1)
        color = tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
        draw.line([(0, y), (SIZE, y)], fill=color)
    return gradient_img


def main():
    canvas = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    canvas.paste(gradient(), (0, 0), squircle_mask())

    draw = ImageDraw.Draw(canvas)
    # 三条横条：宽度递减，纵向等距，模拟一路被压紧的过程
    bars = [
        (232, 300, 792, 372),
        (312, 448, 712, 520),
        (392, 596, 632, 668),
    ]
    for left, top, right, bottom in bars:
        draw.rounded_rectangle((left, top, right, bottom), radius=26, fill=(255, 255, 255, 242))

    canvas.save("app-icon.png")
    print("已生成 app-icon.png")


if __name__ == "__main__":
    main()